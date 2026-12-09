# Extensions off the UI thread

Status: the shape below is agreed; nothing of it is built.

## The problem

An extension is one wasmtime store, one future, polled from the UI
thread's loop (`docs/extension-boundary-design.md`, "The document is
synchronous; the world outside may not be"; `src/plugin_host/driving.rs`).
Its tasks are `async`, but each await that a thread elsewhere answers (a
file read or written by wasmtime-wasi on a blocking thread, a chunk of a
stream) resumes only when the UI thread's loop next polls it, and what the
task computes between awaits is computed on the UI thread: an `async`
task in an instance runs on the thread that polls the instance.

The agent extension downloading and unpacking an agent of the ACP registry
made this visible: 52 MB downloaded and 200 MB unpacked took some 5,500
turns of the loop, while the UI thread was busy for under a second of
them. Reading and writing a megabyte at a time (`1fa3a333`) cut that to
some 300 turns; the work is still paced by, and done on, the UI thread.

## The shape

- **What is of the UI stays on the UI thread, as it is written now.** An
  extension's views, its handlers, `prevent_default()`, `Key::when`,
  `each_layout`, and its tasks that only wait. The host asks and is
  answered during dispatch, as today.
- **Heavy work is done by a second instance of the same component, in a
  store driven on a thread of its own.** It has no views. The extension
  reaches it as it reaches another extension's interface: a WIT interface
  it provides, imported and awaited from a task (`horizon_ui::spawn`).
  What the call gives is set into signals, and from there the path is
  today's: the view's effects write what changed to the document.
- **Only `async` functions cross.** A function that is not `async` is
  answered by polling the provider there and then, on the caller's thread
  (`crate::provided::POLLED`); across threads the UI thread would wait
  for as long as the other instance computes.

Wasm has no other way to compute beside the UI thread today:
shared-everything-threads is at phase 1 and not in wasmtime, the component
model's threads are cooperative, and wasi-threads does not work with
components (read 2026-12-09). Once an instance can start a thread, the
awaited call becomes a computation on a thread of the same instance, and
what crosses is no longer copied; the code that awaits it stays.

An extension names such an interface in its manifest's `background`
(`horizon_ui::plugin(background = ["registry"])`), beside `provides`:
its second instance serves it, and only the extension itself uses it, with
no `uses` entry of its own. What it `provides` to others is served by the
instance its views are in, as now.

The first use is the agent extension's fetching and unpacking of an agent
(`plugins/agent/src/registry.rs`): one `async` function, served by the
second instance. The ACP client and the views stay in the one instance
they are in.

## What it takes

In the host. The consumer's side needs nothing: an `async` call into a
provided interface is carried as `Carried` values, answered through a
oneshot, and its waker (`Woken`, `Wake`) is already told from other
threads (`src/plugin_host/link.rs`). The provider's side, smallest first:

1. `Serving::call` wakes the page before it sends the answer
   (`src/provided.rs`); across threads the page may look and find
   nothing. Send, then wake.
2. `Serving` is `Rc`, `RefCell` and `Cell`, and the work it hands out
   (`Job`, `Calling`) is not `Send`.
3. A store without views: the document's imports panic off the UI thread
   (`horizon_ui::host`'s `shared()` expects an `App`) where they should
   trap.
4. Functions that are not `async`, of an interface served off the UI
   thread, are refused when the extension is read.
5. What drives the instance: a thread, a current-thread runtime,
   `run_concurrent` over the calls sent to it, the watchdog told of each
   poll, what it said when it trapped sent back, and the store dropped on
   its own thread.
6. What the instance leaves for the shell (`Left`, `Asked`) is taken
   only after a poll on the UI thread (`Loaded::take_left`). From another
   thread it is sent, and the page woken.
7. The shell's providers (`src/workspace/extension_calls.rs`) hold what
   stands for the instance on its thread where they hold a `Hold`:
   whether it is idle, letting it go, reading it again, what
   `src/workspace/hosted.rs` calls.

What is unsure: wakes lost between threads; an instance found idle while
a call to it is on its way; the calls under way when the extension is
read again.

In the agent extension: the fetch and unpack behind an interface of its
own, called from where `registry` is called now.

Open:

- What the second instance may reach: the fetch and unpack need the
  extension's `fetch` and `write` access.
- What ends work under way there (the first spike ended a computation
  that never waits by trapping its store).
- Telling when an extension holds the UI thread, and saying which: today
  a poll that outlasts `CALL_LIMIT` (5 s) ends the extension, and nothing
  shorter is told.
- Whether the agent's ACP client moves too. Its views use it in the
  instance, not through `horizon-ext:agent/sessions`: 37 uses, 23 of
  which the interface has a function for; `hosted-sessions.start` opens
  a modal, which an instance without views cannot. And whether the fold
  of a session into what its pane shows (`apply`, `adapt`) moves: on the
  UI thread it takes 2 to 25 ms as a log of 0.2 to 4.4 MiB is opened and
  1 to 6 ms an update (below).

## What crosses synchronously today

`crates/horizon-ui/wit/plugin.wit`'s `document`, and the exports the host
calls during a frame. The counts are uses in the code an extension runs
(`plugins/*`, `crates/horizon-components`, `crates/horizon-ui`), tests
excluded, on `1fa3a333`. All of it stays as it is.

| Kind | Calls |
|---|---|
| A. Writes | `create-*`, `set-*`, `change-classes`, `append`, `insert-before`, `remove`, `detach`, `focus`, `scroll-*`, `listen`, `capture-pointer` |
| B. Values followed | `size`, `scrolled`, `lines`, `selection`, and whether the focus is within an element (`El::has_focus_within`): each its value now and a stream of changes |
| C. Questions answered at once | `bounds-of` (16 uses: menus, sliders, the colour picker, the board, the wiki), `lines` read once (5), `under` (2), `scrolled` read once (2), `attribute` (1), `contains` (1, the wiki) |
| D. Host calls answered at once | `events.handle` returns `prevent-default` and `stop-propagation` (25 and 30 calls in handlers); `after-dispatch` (`dispatched`, 7), `after-layout` (`each_layout`, 6), `run-effects` |

Of the 55 places a handler or a layout hook decides something the host
needs at once, 27 decide the same every time, 11 from the extension's
state, 8 from the event, and 9 from the document as laid out (a slider's
and the colour picker's knobs, the board's drag, a menu flipping above its
button, the wiki's margin).

## How others carry these

Sources were read on 2026-12-09; dates are the sources'.

**Async work beside a UI thread.** GPUI, Swift's concurrency with SwiftUI,
Kotlin's coroutines on Android, Flutter and WPF agree: what touches the
UI's state runs on one thread (actor, isolate), a continuation comes back
to it, and work that computes or blocks is moved off it by name
(`background_spawn`; `@concurrent`, Swift 6.2; `withContext(Dispatchers.Default)`;
`Isolate.run`; `Task.Run`) and awaited. What may cross is held by types
(`Send`, `Sendable`) or copied (Dart's isolates share no memory). A task
ends with what owns it, and of results that overlap the latest is kept.
Whether an event is handled, or its default prevented, is answered during
dispatch on the UI thread; the DOM's passive listeners are the one way
out, and give up preventing. A UI thread held is told: Zed at 100 ms
(release), Apple's tools from 250 ms, Android's ANR and Windows at 5 s.

**Hosts of others' code.** Where extensions build their own UI, their UI
code runs on the UI thread: IntelliJ's plugins on the EDT (heavy work
moved to `Dispatchers.Default`; a freeze dumped at 5 s, reported at 10 s
with the plugin named), Figma's in a sandbox on the main thread (an API
that was all `async`, from an iframe, was given up: hard to write, and
14 s to serialise a large file; 2019). Where they run elsewhere, they
build none: VS Code's extension host (data through providers, keys by
`when` clauses; unresponsive at 3 s, profiled, the extension named), Zed's
wasm extensions. xi-editor's author on its all-asynchronous split: "Async
is a complexity multiplier" (2020).

**A frame late.** What follows the pointer, and where something first
appears, are kept from being a frame late by the side that owns the
document: passive listeners and `touch-action` (Chrome 51 to 73),
Firefox's scroll-linked effects ("something we want to avoid"), React
Native's `useNativeDriver` (2017) and its New Architecture reading layout
synchronously ("at least one frame where the layout was incorrect"
before; 2024-10-23), a slider's knob drawn by the widget, VS Code placing
hovers itself, CSS anchor positioning (Chrome 125). A frame late is
accepted for what goes back to the logic behind.

**Across a boundary.** Writes go one way, in batches, numbered by the
side that makes them (WorkerDOM, Partytown, Dioxus), applied whole
(React Native, facebook/react-native#44111, 2024-04). Questions of the
document are dropped, made asynchronous, answered from a copy, or
answered by blocking (WorkerDOM, Dioxus, Partytown; Servo moved layout
into the script thread in 2024: "the web platform almost always requires
layout to run synchronously with script"). Preventing the default is
declared ahead (WorkerDOM; Dioxus to 0.5), dropped (Partytown), answered
by blocking the UI thread (Dioxus 0.6 on desktop), or run on the UI thread
(Lynx's main thread script). React Native (2024), Servo (2024) and
Flutter (3.29, 2025) all brought input, layout reads and what acts on
them back to the thread that owns the document.

## Measured

`spikes/extension-threads` (a workspace of its own; `./run.sh`), without
Horizon, on wasmtime 51 with component-model-async: one component
instantiated twice, one store called from the thread that made it and one
driven on a `std::thread` by a current-thread runtime.

| | |
|---|---|
| 200 MiB written by the instance on its own thread | 65 ms |
| longest call into the other while it wrote | 42 µs |
| from a message posted to it to its first answer, no frame drawn | 0.2 ms |
| one more instance of a component | 0.4 ms to make; its own linear memory |

- A computation that never waits holds every other call into its
  instance: the epoch's `Yield` lets the thread go, not the instance. It
  is ended by trapping the store (`Interrupt`), in under a millisecond.
- Values set before the work stops to wait reach a frame together when
  sent together; sent apart, frames saw them differ.

The agent's fold over four real logs, in a wasm instance (the spike
removed below, whose figures include wording each unit as a string):
opening a log of 241 KiB, 1.1 MiB, 3.8 MiB and 4.4 MiB held the thread
1.8, 8.3, 22 and 25 ms; one more message, some 1 to 6 ms.
`spikes/extension-threads/fold` times the same fold by its parts.

Tried and removed: a host deciding input from keys, filters and
placements an extension declared ahead (`a521032c`), which changed how a
view is written; a forwarder of an imported interface to an instance on
another thread (`b466a4e2`, `2149627c`), which `src/provided.rs` already
is.

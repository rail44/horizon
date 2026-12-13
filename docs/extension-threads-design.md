# Extensions off the UI thread

Status: built, with the agent extension's fetching and unpacking as its
first use. The decisions are on the board (#150).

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

Measured in a window (2026-12-12, branch `extension-loop-measure`): a task
of a view writing 200 MiB a mebibyte at a time and reading it back took
4.5 to 7 s over some 800 polls, of which the UI thread spent some 250 ms
polling; a wake from another thread waited 15 ms at the median for the
poll after it, and those waits were some 94% of the whole.

## The shape

- **What is of the UI stays on the UI thread, as it is written now.** An
  extension's views, its handlers, `prevent_default()`, `Key::when`,
  `each_layout`, and its tasks that only wait. The host asks and is
  answered during dispatch, as today.
- **Heavy work, and work that is to go on faster than the frames, is an
  `async` function marked `#[background]`**, called and awaited from a
  task (`horizon_ui::spawn`) as it is written. What the call gives is set
  into signals, and from there the path is today's: the view's effects
  write what changed to the document.
- **What such a function is promised is what a function handed to a
  thread is.** Its arguments and its result cross by value; nothing else
  is shared with what called it, and nothing is kept from one call to the
  next. Nothing checks this: a `static` written there is not the caller's,
  and may or may not be there at the next call.
- **Today it runs in a second instance of the same component, in a store
  driven on a thread of its own**, which has no views. The macro writes
  the WIT interface the two instances meet at, from the functions'
  signatures and from the structs marked `#[background]`, which are its
  records; the extension writes no WIT for it and names nothing in its
  manifest.

Wasm has no other way to compute beside the UI thread today:
shared-everything-threads is at phase 1 and not in wasmtime, the component
model's threads are cooperative, and wasi-threads does not work with
components (read 2026-12-09). Once an instance can start a thread, the
awaited call becomes a computation on a thread of the same instance, what
crosses is no longer copied, and the attribute gives way to the
language's own way of starting one; the function and the code that awaits
it stay, which is why the promise above is no more than a thread's.

What an extension `provides` to others is served by the instance its
views are in, as now.

The first use is the agent extension's fetching and unpacking of an agent
(`plugins/agent/src/registry.rs`). The ACP client and the views stay in
the one instance they are in.

## How it is built

In the macro (`crates/horizon-ui-macros/src/plugin.rs`), the functions
marked `#[background]` are one interface of the world's own package
(`horizon-plugin:<name>/background`), imported and exported, with their
records in another both use (`background-types`), so that a record is one
type on both sides. Each function is written out twice: its body as the
export, and under its own name a function that calls the import. The
manifest's `background` names the interface.

In the host:

- **Read** (`src/extension.rs`). An interface the manifest names in
  `background` is one the component exports and imports, with no `uses`
  entry, and is refused if one of its functions is not `async`: a
  function that is not is answered by polling the provider there and
  then, on the caller's thread (`crate::provided::POLLED`), and across
  threads the UI thread would wait for as long as the other instance
  computes.
  It is not among what the extension `provides`: the shell knows nothing
  of it.
- **The second instance** (`src/plugin_host/background.rs`). The
  extension's instance (`Loaded`) holds it. It is made by the first call
  into one of its interfaces, on a thread of its own: the same component,
  a store of its own, the WASI context made again from the manifest's
  `access`, and what answers `fetch` and `start` permits. It serves calls
  as a provider does (`crate::provided::Serving`), which stays on that
  thread.
- **A call.** The first instance's `async` import leaves the call for
  the shell as a call into another extension's interface is left
  (`src/plugin_host/link.rs`); `Loaded::carry_out` sends those of a
  `background` interface to the second instance's thread, and the others
  to the shell's providers as before. The answer comes back through the
  call's oneshot, which wakes the first instance from that thread.
- **What the second instance asks of the shell** (a person's permit for
  a fetch) is left where the first's is, and the first's thread is woken
  to do it.
- **No page.** What changes the page, or follows it, traps in the second
  instance.
- **Limits.** The second instance is held to the memory limit and not to
  `CALL_LIMIT`. It ends with the first: its wasm is stopped at the
  engine's next epoch, and what it waits for is dropped with its store.
  If it traps, the calls it left unanswered are answered with what it
  said, which ends the first instance as an unanswered call into a
  provider does.

In the agent extension, `make_ready` and `fetch_index` are marked
(`plugins/agent/src/lib.rs`); `registry.rs`'s `command` and `refresh`
await them. What is kept between calls is the caller's: what a session is
shown as (the entry's name and icon), and which fetches and which entries
are under way, so that each is done once at a time.

Tested by `tests/preview.rs` (work in the second instance that goes on
past a call's limit is answered; a change to the page there is refused
and said) and by the registry's tests in `tests/agent_view.rs`, which now
download and unpack in the second instance.

Open:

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
- The download and unpacking of the problem above have not been measured
  again with the second instance.
- A resource, which would keep something in the second instance from one
  call to the next, has no way to be written.
- What the second instance asks of the shell beyond the page (a URL
  opened, a session shown) is done as the first's is; nothing holds it to
  less.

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

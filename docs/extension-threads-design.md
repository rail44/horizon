# Extensions off the UI thread

Status: under consultation. Nothing here is decided.

## The problem

An extension is one wasmtime store, one future, polled from the UI
thread's loop (`docs/extension-boundary-design.md`, "The document is
synchronous; the world outside may not be"; `src/plugin_host/driving.rs`).
Its tasks are `async`, but each await that a thread elsewhere answers (a
file read or written by wasmtime-wasi on a blocking thread, a chunk of a
stream) resumes only when the UI thread's loop next polls it, and what the
task computes between awaits is computed on the UI thread.

The agent extension downloading and unpacking an agent of the ACP registry
made this visible: 52 MB downloaded and 200 MB unpacked took some 5,500
turns of the loop, while the UI thread was busy for under a second of
them. Reading and writing a megabyte at a time (`1fa3a333`) cut that to
some 300 turns; the work is still paced by, and done on, the UI thread.

The decision that put the tasks there (board #76, decision 5: "the
document's operations and questions stay synchronous; only the world
outside -- file watching, timers, work behind -- becomes WASI 0.3's async
... whether wasmtime's async tasks can be advanced from the UI thread's
loop is unverified") was Claude's recommendation of 2026-11-13, taken when
no extension had tasks of its own. It is provisional.

The question asked (2026-12-09): can the extension as a whole run off the
UI thread, with something like signals or message queues carrying what
must cross?

## What crosses synchronously today

`crates/horizon-ui/wit/plugin.wit`'s `document`, and the exports the host
calls during a frame. The counts are uses in the code an extension runs
(`plugins/*`, `crates/horizon-components`, `crates/horizon-ui`), tests
excluded, on `1fa3a333`.

| Kind | Calls | Off the UI thread |
|---|---|---|
| A. Writes | `create-*`, `set-*`, `change-classes`, `append`, `insert-before`, `remove`, `detach`, `focus`, `scroll-*`, `listen`, `capture-pointer` | Queue them. `create-*` returns a node number the host made: the guest would number its nodes itself. |
| B. Values followed | `size`, `scrolled`, `lines`, `selection` (each its value now and a stream of changes) | Already a value pushed as it changes. |
| C. Questions answered at once | `bounds-of` (16 uses: menus, sliders, the colour picker, the board, the wiki), `lines` read once (5), `has-focus-within` (5), `under` (2), `scrolled` read once (2), `attribute` (1); `has-focus`, `contains` unused | An answer a frame later, or a copy kept on the guest's side. |
| D. Host calls answered at once | `events.handle` returns `prevent-default` and `stop-propagation` (25 and 30 calls in handlers); `after-dispatch` (`dispatched`, 7), `after-layout` (`each_layout`, 6), `run-effects` | The hardest: the UI thread must know during dispatch. |

What decides `prevent-default` in D:

- Always, for the event on that element: buttons (`pointerdown`,
  `click`), the agent view's floating lists and chips (`mousedown`), the
  slider's and colour picker's presses, the wiki's comment offer.
- From the event alone: the menu (secondary button), the agent view's
  "a character key moves into the field" (target, composition, chord,
  key).
- From the extension's state at that moment: keys (`El::keys`;
  `Key::when` runs a closure that says whether the key is taken, e.g. the
  agent view's `esc` only while answering). The keys are already sent to
  the host for the status bar.

## How others carry these

Sources were read on 2026-12-09; dates are the sources'.

**Writes** go one way, in batches, numbered by the side that makes them:
WorkerDOM (worker-allocated ids, one `postMessage` per microtask, applied
on `requestAnimationFrame`), Partytown (random ids made in the worker),
Dioxus (the VirtualDom allocates `ElementId`s; desktop sends a binary
batch over a socket and waits for it to be applied before running effects,
"to avoid running effects before the dom has been updated"; Blitz keeps a
table from them to its own `NodeId`s). React Native learned that a batch
must be applied whole at the receiving end, or intermediate states reach
the screen (facebook/react-native#44111, 2024-04; RFC0744, 2023-12).

**Questions** are dropped, made asynchronous, answered from a copy, or
answered by blocking:

- WorkerDOM: layout reads unsupported; `getBoundingClientRectAsync`;
  attributes and the tree answered from the worker's own copy.
- Dioxus: element reads (`get_client_rect`, scroll, focus) are futures on
  every renderer; on Blitz, in process, the future is already resolved.
- React Native: the old bridge had only `onLayout`, async, so "at least one
  frame where the layout was incorrect" (blog, 2024-10-23); the New
  Architecture reads the committed tree synchronously in
  `useLayoutEffect`, "consistent but not necessarily up to date"
  (RFC0607, 2023).
- Partytown blocks the worker (`Atomics.wait`, or a synchronous XHR).
- Servo blocked the script thread on the layout thread for each query, and
  in 2024 moved layout into the script thread: "the web platform almost
  always requires layout to run synchronously with script" (PR #31346,
  2024-02-23).

**Preventing the default** is declared ahead, dropped, answered by
blocking the UI thread, or run on the UI thread:

- Declared ahead: WorkerDOM (`{workerDOMPreventDefault: true}`), Dioxus up
  to 0.5 (`prevent_default: "onclick"`: "you cannot conditionally prevent
  default behavior based on the data in the event").
- Dropped: Partytown, via.js, Dioxus liveview.
- Blocking the UI thread: Dioxus 0.6 and later on desktop, a synchronous
  XHR from the webview to Rust for every event (PR #2792, 2024-08; "makes
  all event handling synchronous", blog 2024-12-09).
- Run on the UI thread: Lynx's "main thread script", a handler marked to
  run synchronously on the UI thread, reading state captured from the
  other thread when the component last rendered. React Native's New
  Architecture renders discrete events synchronously on the UI thread.

**The direction they moved:** React Native (2024), Servo (2024) and Flutter
(3.29, 2025: Dart moved onto the platform thread, as the split had made
"most platform interop require serialized and asynchronous message
passing") all brought input, layout reads and what acts on them back to
the thread that owns the document, and kept asynchronous what the person
does not watch frame by frame: bulk rendering, data, work behind.

## Directions for Horizon

1. **Everything off the UI thread, by queues.** Writes batched and applied
   whole each frame; B pushed as now; C made asynchronous or answered from
   copies the host pushes each frame; D declared ahead with `listen`, and
   keys decided by the host from the key list the extension last sent. The
   decisions made from the event alone or from state at that moment
   (above) are lost or become a frame late; `each_layout` code (menus
   placing themselves) shows a frame late.
2. **Everything off the UI thread, the UI thread waiting for D.** As 1,
   but `handle` stays synchronous: the UI thread sends the event and waits
   for the extension's answer (Dioxus desktop). An extension busy between
   awaits delays input by as long as its piece of work.
3. **Split by what must be at once (Lynx, and where React Native, Servo
   and Flutter converged).** What answers D and C, and what places by
   layout, runs on the UI thread; the extension's state and tasks run on
   its own thread. Signals are the channel: the thread that owns a value
   writes it, and the other holds a copy that is pushed when it changes,
   read synchronously where it is (as Lynx's captured values). Whether one
   component runs as two instances, or the SDK splits one extension, is
   open.

## Spike: one extension as two instances

`spikes/extension-threads` (a workspace of its own; `./run.sh` builds the
guest and runs the tests) tries direction 3 without Horizon. One
component, built with wit-bindgen 0.64, is instantiated twice on
wasmtime 51 with component-model-async:

- **The work side**: a store on a `std::thread` of its own, driven by a
  tokio current-thread runtime, with a directory lent through WASI. Its
  export `work.run` waits on `messages.next` and, on `unpack`, writes
  200 MiB a megabyte at a time, setting `state` (`busy`, then `idle`) and
  `done` after each piece through the import `shared.set`.
- **The UI side**: a store on the thread that calls it, each call run to
  its end with `futures::executor::block_on`. As a frame begins the host
  gives it, through `ui.copied`, the last value of each name set since
  the frame before; `ui.key` answers whether a key's default is taken,
  from that copy, during the call; `ui.shown` reads the copies. A key
  can post a message to the work side.

The guest marks where code runs by the export it is entered through, and
a shared value by its name: `Shared::set` on the work side, `Shared::get`
on the UI side. The two instances share no memory; nothing stops the UI
side's code from calling `set`.

Measured (release, 24 cores, the lent directory on tmpfs), with frames
every 16 ms on the test thread:

| | |
|---|---|
| 200 MiB written by the work side | 65 ms |
| frames until the UI side saw `idle` | 4 |
| values set / copies given to the UI side | 202 / 6 |
| `esc` taken | in the 3 frames the copy said `busy`, not after |
| longest UI-side call while the work side wrote | 42 µs |
| from a post to the work side's first `set`, no frame drawn | 0.2 ms |

So a store runs on a thread of its own, and the same component runs on
both sides; the UI side answers at once from copies while the other
writes, and the copies it is given are bounded by frames, not by sets.
Not tried:

- The document on the UI side: `plugin_host::State`'s fields are `Send`
  (`Owned` and `LaidOut` hold `Arc<Mutex<..>>`, `Follow: Send`), but the
  page is reached through `horizon_ui::host`'s thread-local borrow during
  a poll, which the work side would not have.
- The watchdog on the work side, and what ends a piece of work that never
  awaits: the work side reads its next message only between awaits (in
  the spike, `stop` waits for the unpacking).
- Whether copies and the UI side's writes of one frame are applied
  together (React Native's batch question).
- Memory: two instances are two linear memories.

## Open questions

- Whether a store can be moved to its own thread: answered for a store
  with WASI alone (above); for Horizon's, the document's thread-local
  borrow is what stands in the way.
- For 3: how the SDK marks what runs where, and what a view's code may
  capture across. The spike marks it by export and by the side a
  `Shared` is used on, unenforced.
- For 1 and 2: guest-numbered nodes, and the boundary's `u64`s.

# The host's state as streams

Status: decided 2026-12-03 (board #95); built.

What a plugin learns from the host crosses the boundary in one of five
forms, by what it is. The host's state -- what has a value now and
changes -- reaches a plugin as that value and a stream of it, which the
SDK makes one signal of. So the SDK has one thing to do for every state
the host has, and a change to what a guest reaches is made in the WIT
and the host (`crates/horizon-ui/wit/plugin.wit`, `src/plugin_host.rs`),
not by more of the SDK making up for the host's shape.

## Five forms

| What | Form |
|---|---|
| State: a value now, which changes | `tuple<T, stream<T>>`: the value now, then the latest each time it changes |
| An event: something that happened at a node | `events.handle`, with all of the event in its data |
| Input and output: items, each of which counts | `stream<T>` alone: every item, in order |
| Input and output with what came before | `tuple<list<T>, stream<T>>`: the items so far, then every item after, in order |
| A question of the page at a moment | a function taking what is asked about (`under(x, y)`) |

**State.** A function that gives a value with a stream of it gives the
value as it is now, then the latest each time it changes: a value not
read before the next is skipped. Dropping the stream stops it; the host
follows a state only while a plugin holds a stream of it. The value now
is part of the type, so a signal made of it has a value before the view
first draws, without relying on when a read is answered.

**An event** carries all of what happened: `event-data` has a case for
every event the layer dispatches (the pointer's family, the wheel,
scroll, resize, the input method, a drag, a focus event, a platform
keybinding), and a plugin may listen for any of them. A pointer's place
within the element the event is at crosses with it (the DOM's
`offsetX`), as the wheel's turn and, at a drop, what a drag carries.
What a handler reads of other elements is a question: a slider asks
where its track is when it is pressed, as a slider on the web reads
`getBoundingClientRect` in its handler, the press being at the knob as
often as at the track.

**Input and output** is a stream of items none of which may be lost:
the agent program's lines do not cross as one yet (they are `receive`,
an `async func` of its `process`); one that does is a `stream<T>` given
alone.

**Input and output with what came before** gives the items so far as a
list, then every one after: a reader that must know what came before it
acts (the wiki asks a session for an answer only if it was not asked
already) knows where that ends. It is told from a state by its type: a
state's value and its stream's items are one type (a state whose value is
a list is `tuple<list<T>, stream<list<T>>>`, the whole list each time),
and this one's value is a list of its stream's items. So `guest::state`,
which takes a `T` and a stream of `T`, does not take one; the SDK has
nothing for it, a guest reads the list and then the stream as
wit-bindgen gives them. `horizon-ext:agent/sessions`' `messages` is one:
a session's messages so far, then each the agent sends.

**Between extensions** a value crosses through the host
(`src/provided.rs`), which carries a stream in it as well, item by item
and none dropped, whichever form it is in. It carries only a stream of
strings: wasmtime has the host read a stream into a type of the host's
own, not into a value it reads the type of as it goes, as the rest of
what crosses is read. A stream of anything else is refused there.

**A question** takes what it asks about and is answered from the page as
it is while the host has called the plugin (`document.under`). What the
SDK reads again after every layout to see whether it changed is state,
not a question -- but for where an element is: a view that places
something by where another element was laid out (a menu turned upward,
the wiki's comments beside their blocks, the board's posts in view)
asks the page in `each_layout`, the work after a layout, as a page on
the web reads `getBoundingClientRect` in a layout effect.

## The state a plugin follows

- **The workspace**: one record of its sessions, the session of the pane
  with the keys (`focus`) and what the cursor is on (`cursor`). They are
  one value because they refer to each other -- the focus and the cursor
  name sessions of the list -- and a plugin given them apart could see
  the cursor on a session the list does not have yet. A view that uses
  one of them takes it out with a `memo`, which passes a change on only
  when its own value changes. `horizon:ui/sessions` keeps the session's
  types and has no function; reading the sessions is using the
  workspace.
- **The theme's seed** (`theme.theme`).
- **An element's size as laid out** (`document.size`), **how far a
  scrolling element is scrolled and can be** (`document.scrolled`), and
  **how many lines a text field's text takes** (`document.lines`). The
  host tells them after each layout and asks for the page to be laid out
  again when one changed, so what a view does with a size is laid out
  before the frame is painted. A composer as tall as its lines follows
  `lines`, as one on the web is sized by `field-sizing: content`, which
  Blitz does not have. The windowed list (`horizon_ui::windowed`) follows
  its box's size and scroll, its blanks' sizes and each item built's,
  as a list on the web does with a `ResizeObserver` for each item: what
  one layout gives arrives together, and its work is an effect run on
  it.
- **A file's changes** (`files.changes`): a watched file, as the number
  of times it has changed and sat still, or why it cannot be watched.
  The stream holds the watch.
- **Whether a modal view is over the workspace** (the `modal` resource's
  `shown`).
- **What the session list shows of a session an extension hosts**
  (`hosted-sessions`' `summary`), given by the extension to the host.
- **What is selected of the plugin's text** (`document.selection`): for
  each element of its own whose lines of text the selection covers part
  of, that text and the bytes covered, as it is after each layout. The
  web says this with an event, `selectionchange`, at the document; Blitz
  has no such event, and a plugin listens at its own elements, so the
  host compares the selection after each layout, as it does a size.
  The fixture follows it in an effect; the wiki reads it in its work
  after each layout, as it asks the page there which block an element
  of the selection is in and what source it was drawn from
  (`document.contains`, `document.attribute`).
- **Where the focus is, as far as its keys go** (`keys.focused`): the
  keys each element the focus is in keeps, and whether a text field has
  the focus, after each layout. The status bar says it. It is not the
  focus events: the bar is not around the element with the focus, and
  what an element keeps changes with no move of the focus.

Each is one function in its interface, and `uses` names it as it names
any (`workspace.workspace`, or the interface whole). A record and a
function of an interface share one namespace, so the workspace's record
is `state` and the theme's is `seed`.

## On each side

**The host** makes every state's stream with one writer, `Latest<T>`, a
wasmtime `StreamProducer` over the feed of that state: it starts with
the value given now as already given, and at each read gives the value
if it changed since the last given, else waits. A function that gives a
state is that one writer over its feed and nothing else.

**A state of the guest's, for the host** goes the other way the same:
`hosted-sessions`' `summary` gives a session's summary as the value now
and a stream of it. The SDK makes it of a signal with one function,
`horizon_ui::guest::give`, the counterpart of `state`, which writes the
signal's latest each time it changes, until the host lets go of the
stream or what it was made under goes. The host calls `hosted-sessions`
typed (`world hosting`, bound in `src/workspace/hosted.rs`): it is the
host's own interface, and a stream is read into a type of the host's.
What it lends the call is held as any resource a provider hands out is
(`Serving::lending`).

**The SDK** makes every state's signal with one function,
`horizon_ui::guest::state`, which takes what the WIT's function gives:
the signal starts on the value, and a task reads the stream into it for
as long as what made it lasts. A view reads the signal, as it reads any
(`guest::state(workspace::workspace())`). What the SDK keeps beside it
for a state is only what a view is given in place of a signal: a
`Watch` that calls a function at each change of a file, and a modal's
`Close`; the task under either ends, with its stream, through the same
`End` that ends a task when its view goes.

## When a value arrives

A value arrives as the plugin's task reads it, which is when the host
next drives the plugin's tasks, as a wait coming back did before. A plugin that waits on many things one after another (the board
reading its file in many reads) waits a frame each time; that is apart
from this design and not changed by it.

## What goes

`sessions.all` and `sessions.watch`, `workspace.focus`, `cursor` and
`watch`, `theme.current`, `files.watch` and `modal.closed`, with what
the SDK did around them: the task that waited on a watch and read again,
and the reading again after every layout that `El::size` and
`follow_tail` did. Nothing is kept for a plugin built before this: an
extension named in `config.toml`'s `extensions` is built again.

## Later

- The agent program's lines may become a `stream<string>` given alone.

## Stages

1. The workspace as a state, the host's writer and the SDK's function,
   with the list of sessions and the board moved to it. What is checked:
   that a stream the host writes runs in the plugin's `run_concurrent`,
   that a `tuple<T, stream<T>>` is generated and runs, that dropping the
   stream stops the writer, that a value reaches the page no later than a
   watch's did, and that an open stream does not keep a plugin's
   instance.
2. The rest of the state, and what goes.
3. The events with all of their data, and the selection, a field's lines
   and where the focus is as states.

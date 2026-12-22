# Views an agent writes: A2UI

Status: built. A chart component, and drawing a view while the agent is
still writing it, are open.

An agent shows a view of its own making in its session: a form to fill
in, results in a table, choices with a button. It writes it as A2UI 1.0
(<https://a2ui.org>), a list of components and the data they show, and
Horizon draws it with its own components. Nothing an agent sends is run.

## The way of a view

1. Every session is given the MCP server `horizon mcp ui`, as it is the
   board's and the wiki's. Its tools are `show_ui` (a surface, new or in
   place of the one of its name) and `update_ui` (the components and the
   data that change).
2. The view is the call's arguments. The server checks them and answers
   what is wrong and where, so the agent puts it right in the same turn.
   It draws nothing. What was shown it knows for as long as it runs: in a
   session resumed, an update of a surface shown before is refused, and
   the agent told to show it again.
3. The agent extension reads the same call from the session's updates
   (`tool_call_update`'s `rawInput`), and draws a completed one. A
   session resumed replays its calls, so its views are there again.
4. A press of a button is sent as the person's message
   (`session/prompt`): what a person reads first, then A2UI's `action`
   between `<a2ui-action>` tags, which the conversation does not show.

How a call is named differs by agent: `ui__show_ui` (`rad-agent`),
`mcp__ui__show_ui` (Claude), and no name but a `rawInput` of `server`,
`tool` and `arguments` (Codex). `tools::called` knows the three.

The tools are marked `readOnlyHint`: an agent runs them without asking.
Their schema names each component's `id` and `component` and leaves the
rest open; what the rest may be is in the description, which is made from
the catalog.

## The parts

- **`crates/horizon-a2ui`** reads, checks and changes surfaces, and
  evaluates bindings and functions. It has no UI in it, builds for wasm,
  and is used by the server, the session model and the extension. Its
  feature `view` draws a surface; what is outside the surface (a press, a
  page, a file, an image, a sheet over the workspace) it asks of whoever
  places it (`view::Does`). `tests/conformance` holds upstream's suites;
  the cases that do not apply are listed in `tests/conformance.rs`, each
  with why.
- **The session model** makes a completed `show_ui` a part of its turn
  (`TurnPart::Surface`), outside the calls' line. A refused call and an
  `update_ui` stay ordinary calls.
- **The agent extension** (`plugins/agent/src/surfaces.rs`) keeps each
  session's surfaces as they are now, what a person put in included. The
  conversation and the pane draw the same one.

## Components

The basic catalog's, and four of Horizon's own: `Table`, `Code`, `Diff`
and `FileLink`. What differs from the catalog:

- `Video` and `AudioPlayer` are links.
- An image is drawn from a `data:` URL, or from a file under the
  session's directory. One on the web is a link: fetching it tells its
  host that it was seen, and the address can carry what the agent read.
- `DateTimeInput` is a text field that says the form it takes.

Refused, with the reason: a password field (what is put in goes to the
model and into the record), a function that is not the client's
(`callAgentFunction`: nothing answers it), an input whose value is not
bound to the data, a table's column written as text.

## The pane

The extension's view `surface` keeps the session and the surface's name,
and shows the one shown last under that name. An agent asks for it with
`place: "pane"`: it opens beside the session's pane, the keys staying
where they are, and only while that pane is shown (`Place::Aside`). A tab
has one, which the next surface takes. A person opens any surface from
the conversation, or the last by the command `Open the Last Surface
Beside`. A session resumed opens none by itself.

A surface shown again under its name takes the place of the one before,
which is left as a line in the conversation.

## A press

The button says `sent`, and the surface sends nothing more, until the
agent rests with the press's message in its record (known by its surface
and time), or the prompt is refused. A press during a turn waits as any
message sent then does.

What a person has put in is kept while the session is held here. It is
not in the record until it is sent: a session resumed has the values its
agent wrote.

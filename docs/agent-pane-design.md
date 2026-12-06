# Agent pane: the composer's slash commands

The agent's view is the extension `plugins/agent`
(`docs/agent-as-extension-design.md`); closing its pane detaches the
session and only an explicit command ends it (`docs/ux-principles.md`).
This document keeps the one decision of the pane's input the code does
not say the reason for.

The agent's own commands (ACP's available commands: the list in the answer
to `session/new` or `session/resume`, replaced by each
`available_commands_update`) are offered over the composer while what is
typed begins with `/` and has no whitespace yet (a command's name has
none). What follows the `/` narrows them, by name: those that begin with
it first, then those that hold it. The arrows choose one; Enter, Tab or a
click only completes it, putting `/<name> ` in the composer with the caret
after it, and a second Enter sends. Escape puts the list away until the
next keystroke; Enter then sends what is typed as it is. The prompt goes to
the agent as typed; what `/<name>` does is the agent's.

Completion only (as Zed does), rather than sending a command that takes no
input on the first Enter (as Claude Code does): picking one then behaves
the same for every command (2026-12-03). Only commands of ACP's `command`
kind are offered; kinds this client does not know are left out.

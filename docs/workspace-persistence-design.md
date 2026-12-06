# Workspace Persistence Design

The workspace file lets a restarted Horizon restore its tab groups,
splits, focus and session attachments (`crates/horizon-workspace`'s
`persistence`, `src/restore.rs`). It is not a session checkpoint: a
terminal's process and screen stay with `horizon-terminald`, an agent's
record with the agent. The file records only the model needed to put a
workspace back around sessions that are recovered on their own.

## Storage contract

One versioned JSON document, written through a DTO of its own rather than
the `Workspace` type, so the schema can be migrated apart from the model's
refactors. The path, in order: `HORIZON_WORKSPACE_STATE`;
`$XDG_STATE_HOME/horizon/workspace.json`;
`~/.local/state/horizon/workspace.json`.

It records the layout tree with every child's weight, the panes and their
attachments, every known session (detached ones too) with its id, kind,
display number and title, and the display-number counters, so numbers are
not used again after a restart. What is presentation of the moment is not
in it: the sheet over the workspace, workspace mode and its cursor, what a
terminal or an agent shows, approvals, connection state.

A workspace with no tabs is a valid document, and one that reconciles
down to empty stays empty: no terminal is made that nobody asked for.

## Write policy

Every change of the persistent model writes the whole document at once,
to a temporary file in the same directory renamed over the destination: a
reader sees the document before or the one after, never part of one.
There is no `fsync`.

Reconciling with the runtimes' sessions at startup is not a change by the
user. The saved document is not written over until the sessions have been
listed and a valid model made from them; a listing that fails leaves the
file for a later start, which is a different outcome from a listing that
is empty. A document of another version, or one unreadable for a reason
that may pass, is not written over either.

## Reconciling

By session id: a saved session a runtime still has is attached; one it no
longer has is removed with the panes showing it, splits left with one
child are collapsed and empty groups removed, and the active pane is
moved to one that survives; a session only a runtime knows is taken in as
detached.

## Ownership

Session ids are the runtimes' and the records'; pane ids are the model's.
Display numbers and titles are presentation, persisted so `Terminal #N`
stays the same across restarts. One Horizon writes a workspace file at a
time: there is no lock and no merging of writers.

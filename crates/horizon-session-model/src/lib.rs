//! Sessions as views read them (`docs/agent-as-extension-design.md`):
//! a session title's shape ([`title`]), the agent session folded from
//! what its ACP agent sends ([`agent_model`]), adapted for a pane
//! ([`agent_view`], [`agent_display`]). Nothing here needs a runtime, so
//! the shell and an extension (wasm) build it alike.

pub mod agent_display;
pub mod agent_model;
pub mod agent_view;
pub mod title;
pub mod turn;

mod uri;

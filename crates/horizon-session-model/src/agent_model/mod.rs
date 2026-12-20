//! The agent session's model: the fold of one attachment's ACP v2
//! session updates and permission requests into the frame the pane
//! renders, and the structural reading of that frame.

mod fold;
mod queries;
mod transcript;
mod types;

#[cfg(test)]
pub(crate) mod properties;
#[cfg(test)]
mod tests;

pub use fold::{AgentEvent, AgentModel, now_ms};
pub use queries::actionable_pending_approval_identities_in;
pub use transcript::*;
pub use types::*;

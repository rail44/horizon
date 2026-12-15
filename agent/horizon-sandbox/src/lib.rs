//! What the agent's `bash` tool is contained by
//! (`docs/sandbox-runtime-design.md`): the seam to an off-the-shelf sandbox
//! runtime ([`runtime`]) and the over-broad-tree rule filesystem grants are
//! checked by ([`grant`]).

mod grant;
pub mod runtime;

pub use grant::{home_dir, is_overbroad_tree};

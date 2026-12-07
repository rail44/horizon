//! The workspace domain model, shared by both shells: tabs, panes, the
//! N-ary layout tree, session attachments, operations/queries,
//! workspace-mode state, and spatial navigation. Deliberately
//! framework-free (no floem, no gpui) — view projections live in each
//! shell. `SessionId` lives here too: it is the identity the model
//! attaches to panes, and the rest of each shell re-exports it.

mod arrange;
pub mod commands;
mod layout;
pub mod lineage;
mod mode;
mod nav;
mod operations;
pub mod persistence;
mod query;
mod reorder;
mod resize;
mod session;
mod session_id;
pub mod snapshot;
pub mod store;
pub use horizon_session_model::title;
pub mod types;

pub use arrange::Arrangement;
pub use mode::{Cursor, Direction};
pub use operations::{CloseCursorOutcome, Side};
pub use persistence::{
    InventoryError, InventoryReconcile, SessionInventory, WORKSPACE_STATE_VERSION,
    WorkspaceStateError,
};
pub use reorder::Destination;
pub use resize::RESIZE_STEP;
pub use session_id::{SessionId, parse_session_id};
pub use types::{PaneId, PluginPane, SessionKind, SplitAxis, Workspace};

#[cfg(test)]
mod tests;

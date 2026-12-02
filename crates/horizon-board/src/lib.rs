//! A project's task board: its store, an event log a line at a time, the
//! queries over it, and the writes to it (`write`), which the board's one
//! writer -- the board extension's instance -- makes, and which another
//! process hands it (`Store::through`).
pub mod agents;
mod event;
mod model;
mod path;
mod rank;
mod store;
pub mod tools;
pub mod write;

pub use model::{Comment, Item, read_position_advances};
pub use store::{ListResult, Position, Store, StoreError, Writer, locate, sample_envelopes};

pub use event::{BoardEvent, Envelope, ReadReport, SCHEMA, VERSION, read_text};
pub use model::{fold, sorted_by_rank, tree_order};
pub use path::{events_path, events_path_in, main_root};
pub use rank::between as rank_between;
pub use store::read_events;

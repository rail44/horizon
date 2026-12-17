//! Horizon's shell on Blitz: the views and their wiring, as a library the
//! binary and the tests share.

pub mod agent_program;
pub mod application;
pub mod background;
mod config_document;
pub mod control;
pub mod desktop_notify;
mod drawing;
pub mod extension;
pub mod extension_settings;
pub mod fetch;
pub mod finder;
pub mod host_state;
pub mod media_type;
mod momentum;
pub mod permits;
pub mod plugin;
pub mod plugin_host;
pub mod preview;
pub mod primary;
pub mod process;
pub mod provided;
pub mod restore;
mod streams;
pub mod terminal;
pub mod terminald;
pub mod theme_save;
pub mod wake;
mod watch;
pub mod window;
pub mod workspace;

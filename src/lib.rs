//! Horizon's shell on Blitz: the views and their wiring, as a library the
//! binary and the tests share.

pub mod agent;
pub mod agent_acp;
pub mod agent_program;
pub mod application;
pub mod background;
pub mod board;
pub mod control;
pub mod desktop_notify;
pub mod extension;
pub mod finder;
pub mod media_type;
pub mod plugin;
pub mod plugin_host;
pub mod preview;
pub mod primary;
pub mod provided;
pub mod restore;
pub mod terminal;
pub mod terminald;
pub mod theme_save;
pub mod wake;
mod watch;
pub mod window;
pub mod workspace;

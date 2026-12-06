//! The terminal's UI-agnostic brain: the byte-channel-driven session loop
//! (`run_terminal_core` — the stream to a view, the synchronized-update
//! failsafe) plus the contract types it speaks, and the terminal itself
//! (`TerminalCore`, over libghostty-vt), which the daemon's loop and a
//! view each have one of (`docs/terminal-stream-design.md`). No UI
//! dependency.
//!
//! Out of scope: PTY ownership (threads, environment setup) stays in
//! `horizon-terminald`, while color *resolution* against a live theme is
//! the view's (`src/terminal/`). This crate only ever sees bytes in, and hands
//! back logical colors/commands/updates over plain channels.
//!
//! One exception to "plain channels": [`wire`] holds this
//! runtime's hub trait, its version pair, and its schema artifact. remoc is confined to that one
//! module; everything else here stays transport-free.

mod contract;
mod core;
mod session_loop;
mod types;
pub mod wire;

pub use contract::{
    ClipboardDestination, ProgramBlockedOn, ProgramState, TerminalCommand, TerminalKeyInput,
    TerminalNotification, TerminalProgramStatus, TerminalSpawnSpec, TerminalSummary,
    TerminalUpdate,
};
pub use core::{DEFAULT_SCROLLBACK_LINES, KeyStroke, TerminalColorScheme, TerminalCore};
pub use session_loop::{
    CoreReceivers, CoreSenders, HandedCore, StreamCommand, TerminalCoreOptions, core_channels,
    run_handed_terminal_core, run_terminal_core,
};
pub use types::{
    KeyEventKind, NamedColor, TerminalColor, TerminalCursor, TerminalCursorShape, TerminalFrame,
    TerminalLine, TerminalMouseButton, TerminalMouseKind, TerminalMouseModifiers,
    TerminalMouseReport, TerminalRun, TerminalScroll, TerminalSelection, TerminalSelectionKind,
    TerminalSelectionPoint, TerminalSize, TerminalSpan, TerminalStyle, TerminalUnderline,
    fixed_palette_rgb,
};

#[cfg(test)]
mod program_status_probe;
#[cfg(test)]
mod tests;

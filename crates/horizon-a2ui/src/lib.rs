//! A2UI (<https://a2ui.org>), v1.0: views an agent writes as data
//! (`docs/a2ui-design.md`).
//!
//! An agent calls a tool with a surface's components and data ([`tools`]);
//! what it wrote is read and refused by one set of rules ([`validate`])
//! from one list of what there is ([`catalog`]). What a component's
//! properties come to is read from the surface's data ([`evaluate`]), as a
//! person changes it too, and a press of a button goes back as a message
//! ([`action`]). With the feature `view`, `view` draws it.

pub mod action;
pub mod catalog;
pub mod evaluate;
pub mod format;
pub mod pattern;
pub mod pointer;
pub mod surface;
pub mod template;
pub mod tools;
pub mod validate;
#[cfg(feature = "view")]
pub mod view;

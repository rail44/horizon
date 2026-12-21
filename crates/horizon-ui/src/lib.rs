//! Horizon's layer between signals and a `blitz-dom` document.
//!
//! A view function runs once and builds its elements, as nodes of the
//! document. What changes afterwards is a closure over signals, run as an
//! effect that writes one thing — a text node's contents, an attribute, a
//! list's children — when a signal it read changes. Nothing is rendered
//! again and nothing is compared, apart from a keyed list's keys.
//!
//! `blitz-dom` owns CSS (Stylo), layout (Taffy), text (Parley), hit
//! testing, focus and event dispatch. This crate is the only code that
//! names its document: a view builds and changes elements through [`El`]
//! and asks what it needs of the layout through a [`Page`].
//!
//! A pitfall of the document: an element whose children change while it,
//! or an element around it, is `display: none` is laid out, once displayed
//! again, from the children it had, and blitz-dom panics on one that is
//! gone. A view hides such a part another way: no height or no width, and
//! not visible.
//!
//! Built for wasm, the crate is that layer as a plugin has it
//! ([`guest`]): the same names over the host's document.

#[cfg(not(target_family = "wasm"))]
mod app;
mod chord;
mod class;
pub mod commands;
mod component;
#[cfg(not(target_family = "wasm"))]
mod dispatch;
#[cfg(not(target_family = "wasm"))]
mod display_scale;
#[cfg(not(target_family = "wasm"))]
mod el;
#[cfg(not(target_family = "wasm"))]
mod files;
#[cfg(not(target_family = "wasm"))]
mod frame;
#[cfg(target_family = "wasm")]
pub mod guest;
#[cfg(not(target_family = "wasm"))]
pub mod host;
pub mod image_paste;
#[cfg(not(target_family = "wasm"))]
mod input_method;
pub mod keys;
mod list;
mod load;
mod one_of;
#[cfg(not(target_family = "wasm"))]
mod page;
mod reactive;
mod records;
#[cfg(not(target_family = "wasm"))]
mod shared;
#[cfg(not(target_family = "wasm"))]
mod sheet;
#[cfg(not(target_family = "wasm"))]
pub mod testing;
mod title;
#[cfg_attr(not(target_family = "wasm"), allow(dead_code))]
mod url_parts;
mod value;
#[cfg(target_family = "wasm")]
pub mod windowed;
#[cfg_attr(not(target_family = "wasm"), allow(dead_code))]
mod windowed_range;

#[cfg(not(target_family = "wasm"))]
pub use app::{App, Live};
#[cfg(not(target_family = "wasm"))]
pub use dispatch::{capture_pointer, prevent_default, stop_propagation};
#[cfg(not(target_family = "wasm"))]
pub use el::{El, copy, cursor_changed, el, is_text_field, request_paste, svg};
#[cfg(not(target_family = "wasm"))]
pub use frame::{each_effects, frame, relayout};
#[cfg(target_family = "wasm")]
pub use guest::{
    Bounds, El, Page, capture_pointer, dispatched, each_layout, el, is_text_field, prevent_default,
    relayout, stop_propagation, svg,
};
#[cfg(not(target_family = "wasm"))]
pub use input_method::{InputPurpose, input_purpose};
#[cfg(not(target_family = "wasm"))]
pub use page::{Bounds, Page, dispatched, each_layout};

pub use chord::Chord;
pub use class::{Class, Classes, Sheet};
pub use component::Component;
pub use horizon_ui_macros::{css_module, plugin};
pub use image_paste::PastedImage;
pub use list::{Children, Keyed};
pub use load::{Resource, spawn};
pub use one_of::OneOf;
pub use reactive::{
    Accessor, Callback, Owner, Setter, Stored, effect, memo, on_cleanup, signal, untrack,
};
pub use value::{ClassList, Value};

#[cfg(not(target_family = "wasm"))]
pub use blitz_dom;
pub use blitz_traits;

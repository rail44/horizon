//! An image pasted from the clipboard: the event a field that takes one
//! hears it as, and what it is handed.
//!
//! A view takes images with [`El::on_paste_image`](crate::El::on_paste_image).
//! Where the focus is in such a field, the shell asks the clipboard for an
//! image in place of its text, and hands it to that field alone: not once
//! the focus has moved from it. One larger than [`LIMIT`] is handed over
//! without its bytes (board #140).

/// The name of the event a view hears a pasted image as.
pub const EVENT: &str = "paste-image";

/// The most an image pasted may be, as a view is handed it: of a larger
/// one it is told only that it was pasted (board #140).
pub const LIMIT: usize = 16 << 20;

/// An image pasted, as a view that takes one is handed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PastedImage {
    /// The MIME type of the bytes, as the clipboard named the format
    /// they were read in.
    pub mime_type: String,
    /// The bytes, as the clipboard held them: none where they are more
    /// than [`LIMIT`].
    pub bytes: Option<Vec<u8>>,
}

#[cfg(not(target_family = "wasm"))]
mod host {
    use std::rc::Rc;

    use blitz_dom::NodeId;

    use super::{LIMIT, PastedImage};
    use crate::shared::{enter, shared};

    /// What takes an image pasted at a node.
    pub(crate) type Taker = Rc<dyn Fn(&PastedImage)>;

    /// What takes an image at `node` or at the nearest element around it.
    fn taker(node: NodeId) -> Option<Taker> {
        let shared = shared();
        let document = shared.document.borrow();
        let mut at = Some(node);
        while let Some(node) = at {
            if let Some(taker) = shared.images.borrow().get(&node).cloned() {
                return Some(taker);
            }
            at = document.get_node(node).and_then(|node| node.parent);
        }
        None
    }

    /// The field the focus is in, if it or an element around it takes a
    /// pasted image: the shell asks for the clipboard's image then, in
    /// place of its text.
    pub fn field() -> Option<NodeId> {
        let focused = shared().document.borrow().get_focussed_node_id()?;
        taker(focused).map(|_| focused)
    }

    /// Hands the image `mime_type` of `bytes` to the field `field` the
    /// paste was made in, if it is still the focus and still there: the
    /// nearest element at it or around it that takes one hears it.
    /// Whether it was handed over.
    pub fn paste(field: NodeId, mime_type: &str, bytes: Vec<u8>) -> bool {
        let shared = shared();
        let still_the_field = {
            let document = shared.document.borrow();
            document.get_node(field).is_some() && document.get_focussed_node_id() == Some(field)
        };
        if !still_the_field {
            return false;
        }
        let Some(taker) = taker(field) else {
            return false;
        };
        enter(&shared);
        taker(&PastedImage {
            mime_type: mime_type.to_string(),
            bytes: (bytes.len() <= LIMIT).then_some(bytes),
        });
        // What the handler wrote, as a paste of text's handler's is.
        crate::frame::run_effects(&shared);
        true
    }
}

#[cfg(not(target_family = "wasm"))]
pub(crate) use host::Taker;
#[cfg(not(target_family = "wasm"))]
pub use host::{field, paste};

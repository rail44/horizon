//! What the display's scale asks of a frame that blitz-dom does not do:
//! styles computed again when it changes, and the layout rounded to the
//! display's pixels when it is fractional.
//!
//! Some computed values are in the display's pixels: a border's width is
//! made a whole number of them (at 150 % a `1px` border is two thirds of a
//! CSS pixel). blitz-dom builds the style system's device again when the
//! scale changes, but computes no element's style again, so the elements
//! styled before it keep the widths of the scale before: a page laid out
//! at a scale of 1 and then at 150 % keeps its `1px` borders a whole CSS
//! pixel, one and a half display pixels, wide. So when the scale has
//! changed since the styles were last computed, they all are again, as
//! blitz-dom has them for a change of color scheme.
//!
//! blitz-dom rounds the layout it computes to whole CSS pixels
//! (`taffy::round_layout`, inside its resolve). At a fractional scale a
//! whole CSS pixel is not a whole number of the display's pixels: at 150 %
//! a box lands on half a pixel, a `1px` border (which reaches layout as
//! two thirds of a CSS pixel, one display pixel) comes out either one CSS
//! pixel wide, drawn blurred across two display pixels, or not at all, and
//! the sides of one box differ.
//!
//! So after each resolve the layout is rounded again, from the same
//! unrounded layout, by taffy's own `round_layout` -- handed every length
//! in display pixels, which it rounds to whole numbers, and giving back
//! CSS pixels.
//!
//! Each length is first put on a grid of a sixty-fourth of a display
//! pixel. Two edges meant to meet -- a boundary's far side and the start
//! of the box after it -- come out of the layout's arithmetic a few
//! hundred-thousandths of a pixel apart (419.5 and 419.49997), and where
//! they are on a half pixel the two are rounded opposite ways: the box
//! starts on the boundary's line instead of after it, and the focus drawn
//! just outside the box lies beside that line, not on it. On the grid the
//! two are the same number, and a sum of lengths on it is exact.
//!
//! Upstream's fix rounds to the same grid inside blitz-dom
//! (DioxusLabs/blitz#902, for #837); once a Blitz with it is in, this goes.

use std::cell::Cell;

use blitz_dom::{BaseDocument, Node, RestyleHint, dom_node_id, taffy_node_id};
use taffy::geometry::{Point, Rect, Size};
use taffy::{Layout, NodeId, RoundTree, ScrollableOverflow, TraversePartialTree, TraverseTree};

/// Before `document` is resolved: has its every element's style computed
/// again if its scale is not `styled_at`, the scale its styles were
/// computed at, which it then is.
pub(crate) fn restyle_on_a_new_scale(document: &mut BaseDocument, styled_at: &Cell<f32>) {
    let scale = document.viewport().scale();
    if styled_at.replace(scale) == scale {
        return;
    }
    let Some(root) = document.try_root_element().map(|root| root.id) else {
        return;
    };
    if let Some(root) = document.get_node_mut(root) {
        root.set_restyle_hint(RestyleHint::recascade_subtree());
    }
}

/// Rounds `document`'s layout, just resolved, to whole display pixels.
///
/// At a whole-number scale a whole CSS pixel is already a whole number of
/// display pixels, and the layout blitz-dom rounded is left as it is.
pub(crate) fn round_to_device_pixels(document: &mut BaseDocument) {
    let scale = document.viewport().scale();
    if scale.fract() == 0. {
        return;
    }
    let root = taffy_node_id(document.root_element().id);
    taffy::round_layout(&mut DevicePixels { document, scale }, root);
    // What blitz-dom worked out from the layout it rounded is kept for as
    // long as its geometry generation lasts: where a box over others (one
    // with a `z-index`) is, worked out by the hit test that follows the
    // pointer at the end of its resolve, and painted there. A scroll write
    // is the one way to start another generation from outside; the scroll
    // is left as it is.
    let scroll = document.viewport_scroll();
    document.set_viewport_scroll(scroll);
}

/// The document's layout tree as taffy rounds it: the tree blitz-dom lays
/// out (its layout children, and the boxes taken out of the flow by
/// their containing block), with lengths in display pixels.
struct DevicePixels<'a> {
    document: &'a mut BaseDocument,
    scale: f32,
}

impl DevicePixels<'_> {
    fn node(&self, id: NodeId) -> &Node {
        (self.document.get_node(dom_node_id(id))).expect("a node of the layout tree")
    }

    fn layout_children(&self, id: NodeId) -> Vec<NodeId> {
        let children = self.node(id).layout_children.borrow();
        (children.iter().flatten().map(|child| taffy_node_id(*child))).collect()
    }
}

impl TraversePartialTree for DevicePixels<'_> {
    type ChildIter<'a>
        = std::vec::IntoIter<NodeId>
    where
        Self: 'a;

    fn child_ids(&self, id: NodeId) -> Self::ChildIter<'_> {
        self.layout_children(id).into_iter()
    }

    fn child_count(&self, id: NodeId) -> usize {
        self.node(id)
            .layout_children
            .borrow()
            .as_ref()
            .map_or(0, |children| children.len())
    }

    fn get_child_id(&self, id: NodeId, index: usize) -> NodeId {
        let children = self.node(id).layout_children.borrow();
        taffy_node_id(children.as_ref().expect("a node with children")[index])
    }
}

impl TraverseTree for DevicePixels<'_> {}

impl RoundTree for DevicePixels<'_> {
    fn get_unrounded_layout(&self, id: NodeId) -> Layout {
        let scale = self.scale;
        mapped(*self.node(id).unrounded_layout(), |length| {
            (length * scale * GRID).round() / GRID
        })
    }

    fn set_final_layout(&mut self, id: NodeId, rounded: &Layout) {
        let scale = self.scale;
        let node =
            (self.document.get_node_mut(dom_node_id(id))).expect("a node of the layout tree");
        // What taffy rounds, back in CSS pixels; the rest as laid out,
        // as taffy itself leaves it.
        let mut layout = *node.unrounded_layout();
        let rounded = mapped(*rounded, |length| length / scale);
        layout.location = rounded.location;
        layout.size = rounded.size;
        layout.scrollable_overflow_rect = rounded.scrollable_overflow_rect;
        layout.scrollbar_size = rounded.scrollbar_size;
        layout.border = rounded.border;
        layout.padding = rounded.padding;
        let was = std::mem::replace(node.final_layout_mut(), layout);
        hold_scroll(node, &was, &layout);
    }

    fn is_out_of_flow(&self, id: NodeId) -> bool {
        (self.node(id).out_of_flow).load(std::sync::atomic::Ordering::Relaxed)
    }

    fn hoisted_child_count(&self, id: NodeId) -> usize {
        self.node(id).hoisted_children.borrow().len()
    }

    fn get_hoisted_child_id(&self, id: NodeId, index: usize) -> NodeId {
        taffy_node_id(self.node(id).hoisted_children.borrow()[index])
    }
}

/// Keeps a box's scroll in the range of its layout rounded here, `now`, as
/// blitz-dom keeps it in that of the layout it rounded, `was`: a box it
/// left at its end is at the end of this one, and one past this one's end
/// is taken back to it. (So a box at its end is scrolled exactly as far as
/// it can be, at any scale.)
fn hold_scroll(node: &mut Node, was: &Layout, now: &Layout) {
    let held = |offset: f64, was_end: f32, end: f32| match offset > 0.
        && (offset >= f64::from(was_end) || offset > f64::from(end))
    {
        true => f64::from(end),
        false => offset,
    };
    let offset = *node.scroll_offset();
    let (x, y) = (
        held(offset.x, was.scroll_width(), now.scroll_width()),
        held(offset.y, was.scroll_height(), now.scroll_height()),
    );
    if (x, y) != (offset.x, offset.y) {
        let offset = node.scroll_offset_mut();
        (offset.x, offset.y) = (x, y);
    }
}

/// The grid, in parts of a display pixel, every length is put on before it
/// is rounded.
const GRID: f32 = 64.;

/// `layout` with `length` applied to each of the lengths taffy rounds.
fn mapped(layout: Layout, length: impl Fn(f32) -> f32) -> Layout {
    let rect = |rect: Rect<f32>| rect.map(&length);
    let overflow = layout.scrollable_overflow_rect;
    Layout {
        location: Point {
            x: length(layout.location.x),
            y: length(layout.location.y),
        },
        size: Size {
            width: length(layout.size.width),
            height: length(layout.size.height),
        },
        scrollable_overflow_rect: ScrollableOverflow::new(
            rect(overflow.rect()),
            overflow.is_reversed(),
        ),
        scrollbar_size: Size {
            width: length(layout.scrollbar_size.width),
            height: length(layout.scrollbar_size.height),
        },
        border: rect(layout.border),
        padding: rect(layout.padding),
        ..layout
    }
}

//! A frame: the effects of what was written, a layout, the work that
//! follows a layout, and again while that work asks for it.

use std::cell::RefCell;
use std::rc::Rc;

use any_spawner::Executor;
use blitz_dom::{BaseDocument, NodeId};

use crate::display_scale::{restyle_on_a_new_scale, round_to_device_pixels};
use crate::el::El;
use crate::input_method::place_input_method;
use crate::shared::{Focus, Shared, current, enter, shared};

/// How many times a frame lays out before it is painted as it is.
const LAYOUTS_A_FRAME: usize = 8;

/// Runs the effects of the signals written so far, and the changes to the
/// document that were left for when it is free.
pub(crate) fn run_effects(shared: &Rc<Shared>) {
    enter(shared);
    poll_effects(shared);
    loop {
        let later = std::mem::take(&mut *shared.later.borrow_mut());
        if later.is_empty() {
            break;
        }
        for work in later {
            work(&mut shared.document.borrow_mut());
        }
        poll_effects(shared);
    }
}

/// This thread's effects, and those run alongside them.
fn poll_effects(shared: &Shared) {
    Executor::poll_local();
    run_kept(shared, &shared.effects, |work| work());
    // What that work spawned (`crate::spawn`) takes its first turn in this
    // frame: spawning wakes nothing, and the next frame may be a while.
    Executor::poll_local();
}

/// Runs the work `kept` holds, and keeps what it registers while it runs
/// for the next run: work whose owner has gone is dropped instead.
fn run_kept<W>(shared: &Shared, kept: &RefCell<Vec<(u64, W)>>, mut run: impl FnMut(&mut W)) {
    // Taken out while it runs: work may register more, or retire some.
    let mut work = std::mem::take(&mut *kept.borrow_mut());
    work.retain(|(id, _)| !shared.retired.borrow_mut().remove(id));
    for (_, work) in &mut work {
        run(work);
    }
    work.append(&mut kept.borrow_mut());
    *kept.borrow_mut() = work;
}

/// Runs `work` whenever the signals' effects run, with the document free
/// to change, for as long as what it was made under lasts: how a graph
/// that is not this thread's (a plugin's) has its effects run at the
/// same times.
pub fn each_effects(work: impl FnMut() + 'static) {
    let id = crate::shared::fresh_id();
    shared().effects.borrow_mut().push((id, Box::new(work)));
    if reactive_graph::owner::Owner::current().is_some() {
        reactive_graph::owner::on_cleanup(move || {
            if let Some(shared) = current() {
                shared.retired.borrow_mut().insert(id);
            }
        });
    }
}

/// From [`each_layout`](crate::each_layout) work: what it wrote changes
/// the layout it has just read, and the document is laid out again before
/// it is painted.
pub fn relayout() {
    shared().relayout.set(true);
}

/// Lays the current app's document out for a frame at the animation clock
/// `seconds`: what a shell calls before it paints, in place of resolving
/// the document itself.
pub fn frame(seconds: f64) {
    if let Some(shared) = current() {
        frame_of(&shared, seconds);
    }
}

pub(crate) fn frame_of(shared: &Rc<Shared>, seconds: f64) {
    enter(shared);
    shared.clock.set(seconds);
    lay_out(shared, seconds);
    before_paint(shared, &mut shared.document.borrow_mut());
    flush_pending_events(shared);
    // What a handler wrote is laid out before it is painted.
    if shared.written_since_layout.get() {
        lay_out(shared, seconds);
    }
}

/// Lays the document out before a pointer's event is handed to it, if it
/// was written to since it was last laid out. Blitz finds the element
/// under the pointer, and where the pointer is in it, from the boxes of
/// the last layout, adding up an element's place through the boxes it was
/// laid out in: a box whose node was removed since is not there to read,
/// and that panics (a view dropped elsewhere, and the pointer moved again
/// before a frame). Laid out at the last frame's clock, with the work that
/// follows a layout, as a frame lays it out.
pub(crate) fn lay_out_if_written(shared: &Rc<Shared>) {
    if shared.written_since_layout.get() {
        enter(shared);
        lay_out(shared, shared.clock.get());
    }
}

/// Lays the document out, and again while the work that follows a layout
/// wrote to it or asked for it. Blitz paints from lists a layout builds,
/// so the document is painted only as last laid out: a node removed after
/// a layout is still in those lists, and painting it panics (board #115).
fn lay_out(shared: &Rc<Shared>, seconds: f64) {
    for _ in 0..LAYOUTS_A_FRAME {
        shared.written_since_layout.set(false);
        {
            let mut document = shared.document.borrow_mut();
            restyle_on_a_new_scale(&mut document, &shared.styled_at);
            document.resolve(seconds);
            round_to_device_pixels(&mut document);
            after_layout(shared, &mut document);
        }
        // What the layout queued (an element's size changed, `on_resize`),
        // heard before the frame is painted, as blitz-shell's own
        // `resolve_and_settle` has it.
        flush_pending_events(shared);
        let asked = shared.relayout.take();
        if !asked && !shared.written_since_layout.get() {
            return;
        }
        run_effects(shared);
    }
    // Out of layouts with work still writing: laid out once more without
    // it, so what is painted is what is there.
    if shared.written_since_layout.replace(false) {
        let mut document = shared.document.borrow_mut();
        document.resolve(seconds);
        round_to_device_pixels(&mut document);
    }
}

/// Dispatches the events the document queued outside a dispatch: those of
/// a change made to it directly, as the focus moved by `set_focus_to`
/// (blitz-dom queues them, and the embedder takes them out). Left in the
/// queue, they would reach their targets only at the next input event,
/// when what the targets were in may be gone.
pub(crate) fn flush_pending_events(shared: &Rc<Shared>) {
    if !shared.document.borrow().has_pending_events() {
        return;
    }
    let mut document = shared.document.clone();
    let handler = crate::dispatch::Dispatch(shared.clone());
    blitz_dom::EventDriver::new(&mut document as &mut dyn blitz_dom::Document, handler)
        .flush_pending_events();
}

/// The work that follows a layout, and the changes it asked for.
fn after_layout(shared: &Shared, document: &mut BaseDocument) {
    // (Before the work that follows: a list that builds what is in view
    // reads where it is scrolled to.)
    for element in shared.revealing.take() {
        reveal(document, element);
    }
    // Taken out while it runs: work may register more, or retire some.
    run_kept(shared, &shared.laid_out, |work| work(document));
    // What that work asked to change (a scroll): nothing an effect waits
    // on, and not something to leave for the next frame.
    let later = std::mem::take(&mut *shared.later.borrow_mut());
    for change in later {
        change(document);
    }
}

/// Scrolls each scrolling element `element` is inside, innermost first, as
/// little as it takes for `element` to be in its view.
fn reveal(document: &mut BaseDocument, element: NodeId) {
    let mut at = document.get_node(element).and_then(|node| node.parent);
    while let Some(id) = at {
        let Some(node) = document.get_node(id) else {
            return;
        };
        at = node.parent;
        if !node.is_scroll_container() {
            continue;
        }
        // (Blitz takes a box's own scroll off where it puts the box, as it
        // does that of the boxes around: put back, it is where the view is.)
        let scrolled = node.scroll_offset();
        // (Asked of the page, which has no box for an element taken out
        // of it: the row of a pane in a tab not shown.)
        let page = crate::page::Page(document);
        let (Some(target), Some(mut view)) = (page.bounds(El(element)), page.bounds(El(id))) else {
            return;
        };
        view.x += scrolled.x;
        view.y += scrolled.y;
        // The distance along one axis that brings the target in: none
        // where it is in, or as big as the view and over it.
        let by = |start: f64, size: f64, view_start: f64, view_size: f64| {
            let before = start - view_start;
            let after = (start + size) - (view_start + view_size);
            match (before < 0., after > 0.) {
                (true, false) => before,
                (false, true) => after.min(before),
                _ => 0.,
            }
        };
        let x = by(target.x, target.width, view.x, view.width);
        let y = by(target.y, target.height, view.y, view.height);
        if x != 0. || y != 0. {
            document.scroll_by(id, x, y, blitz_dom::ScrollBehavior::Instant);
        }
    }
}

/// What follows the last layout before a paint.
fn before_paint(shared: &Shared, document: &mut BaseDocument) {
    if let Some(Focus {
        element,
        within,
        asked,
    }) = shared.focus.take()
    {
        let inside = |mut at: Option<NodeId>| {
            while let Some(id) = at {
                if id == element {
                    return true;
                }
                at = document.get_node(id).and_then(|node| node.parent);
            }
            false
        };
        let (element, within) = match asked {
            Some(asked) if within && asked != element && inside(Some(asked)) => (asked, false),
            _ => (element, within),
        };
        let mut pending = vec![element];
        while let Some(id) = pending.pop() {
            let Some(node) = document.get_node(id) else {
                continue;
            };
            let field =
                (node.element_data()).is_some_and(|element| element.text_input_data().is_some());
            if !within || field || node.attr(blitz_dom::local_name!("tabindex")).is_some() {
                document.set_focus_to(id);
                break;
            }
            pending.extend(node.children.iter().rev().copied());
        }
    }
    place_input_method(shared, document);
}

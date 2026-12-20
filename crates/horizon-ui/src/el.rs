//! Building and changing elements.

use std::rc::Rc;

use blitz_dom::{BaseDocument, LocalName, NodeId, QualName, RestyleHint, ns};
use blitz_traits::events::{DomEvent, DomEventData};
use reactive_graph::effect::Effect;

use crate::component::Component;
use crate::image_paste::PastedImage;
use crate::input_method::InputPurpose;
use crate::list::Children;
use crate::reactive::Accessor;
use crate::shared::{
    Focus, Handler, Handlers, TextTarget, drop_node, inside, name, shared, with_document, write,
};
use crate::value::{ClassList, Given, Value};

/// An element being built: a node of the document already.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct El(pub NodeId);

pub fn el(tag: &str) -> El {
    let tag = QualName::new(None, ns!(html), LocalName::from(tag));
    El(with_document(|document| {
        document.mutate().create_element(tag, Vec::new())
    }))
}

/// An element of SVG (`svg`, and what is drawn inside it): as a browser's
/// `createElementNS`, where [`el`] is its `createElement`, whose elements
/// are HTML's whatever their name.
pub fn svg(tag: &str) -> El {
    let tag = QualName::new(None, ns!(svg), LocalName::from(tag));
    El(with_document(|document| {
        document.mutate().create_element(tag, Vec::new())
    }))
}

/// Puts `child` at the end of `parent`.
pub(crate) fn append(document: &mut BaseDocument, parent: NodeId, child: NodeId) {
    document.mutate().append_children(parent, &[child]);
    put_on_page(document, &[child]);
}

/// Has the styles of `nodes`, just put in a parent, and of what is in
/// them, worked out again where blitz-dom would not, once they are on the
/// page.
///
/// An element that was on the page and was taken out keeps the styles it
/// had, and what is added inside it while it is out has none. blitz-dom
/// styles again what is put straight into an element on the page, but not
/// what is inside it, and a styled element put somewhere else that way
/// keeps the styles of where it was:
///
/// - a styled element with an unstyled one inside is not looked into for
///   it, and the layout that follows would read styles that are not
///   there: it is marked as having something to style;
/// - a styled element inside an unstyled one (moved into something new
///   while that was off the page) keeps the styles of where it was, and
///   the rules of where it is now are not read -- nor are classes changed
///   above it meanwhile, which do not look past an unstyled element: it
///   is styled again, with all inside it.
pub(crate) fn put_on_page(document: &mut BaseDocument, nodes: &[NodeId]) {
    let on_the_page = (nodes.first())
        .and_then(|node| document.get_node(*node))
        .is_some_and(|node| node.flags.is_in_document());
    if !on_the_page {
        return;
    }
    let mut pending = nodes.to_vec();
    let mut moved = Vec::new();
    while let Some(id) = pending.pop() {
        let Some(node) = document.get_node(id) else {
            continue;
        };
        let styled = node.primary_styles().is_some();
        let mut marked = false;
        for inside in &node.children {
            let Some(found) = document.get_node(*inside) else {
                continue;
            };
            if found.element_data().is_none() {
                continue;
            }
            let found_styled = found.primary_styles().is_some();
            if !styled && found_styled {
                // (Styled again with all inside it: not looked into here.)
                moved.push(*inside);
                continue;
            }
            pending.push(*inside);
            if styled && !marked && !found_styled {
                node.set_dirty_descendants();
                node.mark_ancestors_dirty();
                marked = true;
            }
        }
    }
    for id in moved {
        if let Some(node) = document.get_node_mut(id) {
            node.set_restyle_hint(RestyleHint::restyle_subtree());
        }
    }
}

/// Whether `node` is a field text is typed into, where a key that is a
/// character is typed rather than pressed.
pub fn is_text_field(node: NodeId) -> bool {
    with_document(|document| {
        (document.get_node(node))
            .and_then(|node| node.element_data())
            .is_some_and(|element| matches!(&*element.name.local, "input" | "textarea"))
    })
}

impl El {
    /// An attribute, as it is or following what gives it.
    pub fn attr(self, attribute: &str, value: impl Value<String>) -> Self {
        let attribute = name(attribute);
        let set = move |value: &str| {
            with_document(|document| {
                document
                    .mutate()
                    .set_attribute(self.0, attribute.clone(), value)
            })
        };
        match value.value() {
            Given::Fixed(value) => set(&value),
            Given::Read(read) => {
                Effect::new(move |_| set(&read()));
            }
        }
        self
    }

    /// Adds classes to the element's: a CSS module's (whose sheet comes
    /// into the document with it), or the page's own by name. Classes
    /// that follow what gives them are taken off and put on as that
    /// changes, beside the ones the element has otherwise.
    pub fn class(self, classes: impl Value<ClassList>) -> Self {
        match classes.value() {
            Given::Fixed(classes) => {
                with_document(|document| crate::sheet::change(document, self.0, &[], &classes));
            }
            Given::Read(read) => {
                Effect::new(move |earlier: Option<Vec<String>>| {
                    let classes = read();
                    let earlier = earlier.unwrap_or_default();
                    with_document(|document| {
                        crate::sheet::change(document, self.0, &earlier, &classes)
                    })
                });
            }
        }
        self
    }

    /// One property of the element's own style, as it is or following
    /// what gives it.
    pub fn style(self, property: &str, value: impl Value<String>) -> Self {
        let property = property.to_string();
        let set = move |value: &str| {
            with_document(|document| {
                (document.mutate()).set_style_property(self.0, &property, value)
            })
        };
        match value.value() {
            Given::Fixed(value) => set(&value),
            Given::Read(read) => {
                Effect::new(move |_| set(&read()));
            }
        }
        self
    }

    /// Puts a component's element at the end of this one's.
    pub fn child(self, child: impl Component) -> Self {
        let child = child.view();
        with_document(|document| append(document, self.0, child.0));
        self
    }

    /// Puts children at the end of this element's, in order: components
    /// built once, or children that follow a list ([`Accessor::map_keyed`](crate::Accessor::map_keyed)).
    pub fn children(self, children: impl Children) -> Self {
        children.put(self);
        self
    }

    /// A text node at the end of the element's children, as it is or
    /// following what gives it.
    pub fn text(self, text: impl Value<String>) -> Self {
        let text = text.value();
        let node = with_document(|document| {
            let mut mutator = document.mutate();
            let node = match &text {
                Given::Fixed(text) => mutator.create_text_node(text),
                Given::Read(_) => mutator.create_text_node(""),
            };
            mutator.append_children(self.0, &[node]);
            node
        });
        if let Given::Read(read) = text {
            Effect::new(move |_| {
                let text = read();
                with_document(|document| document.mutate().set_node_text(node, &text));
            });
        }
        self
    }

    /// Scrolls a scrolling element to a place in its content.
    pub fn scroll_to(self, x: f64, y: f64) -> Self {
        write(move |document| document.scroll_to(self.0, x, y, blitz_dom::ScrollBehavior::Instant));
        self
    }

    /// Scrolls a scrolling element by an amount.
    pub fn scroll_by(self, x: f64, y: f64) -> Self {
        write(move |document| document.scroll_by(self.0, x, y, blitz_dom::ScrollBehavior::Instant));
        self
    }

    /// Scrolls what the element is inside, as little as it takes, for it
    /// to be in view (`scrollIntoView`, nearest): once the document is next
    /// laid out, when where the element is is known.
    pub fn scroll_into_view(self) -> Self {
        let shared = shared();
        shared.revealing.borrow_mut().push(self.0);
        shared.written.set(true);
        self
    }

    /// Replaces what a text field holds. Text that is not what it held
    /// puts the caret at its end, as setting a field's `value` does on the
    /// web: what is typed next follows it.
    pub fn set_value(self, text: &str) -> Self {
        let text = text.to_string();
        write(move |document| {
            let held = (document.get_node(self.0))
                .and_then(|node| node.element_data()?.text_input_data())
                .map(|input| input.editor.text().to_string());
            (document.mutate()).set_attribute(self.0, name("value"), &text);
            if held.is_some_and(|held| held != text) {
                document.with_text_input(self.0, |mut editor| editor.move_to_text_end());
            }
        });
        self
    }

    /// Takes the element out of where it is, whole, to be put somewhere
    /// else: what it holds (typed text, a scroll position) goes with it.
    pub fn detach(self) -> Self {
        write(move |document| {
            // (It may have been removed since: a pane closed.)
            if document.get_node(self.0).is_none() {
                return;
            }
            // blitz-dom puts what is taken out back at the start of its
            // scroll: each box is given where it was again.
            let mut scrolled = Vec::new();
            let mut pending = vec![self.0];
            while let Some(id) = pending.pop() {
                let Some(node) = document.get_node(id) else {
                    continue;
                };
                pending.extend(node.children.iter().copied());
                if !node.is_element() {
                    continue;
                }
                let offset = *node.scroll_offset();
                if (offset.x, offset.y) != (0., 0.) {
                    scrolled.push((id, offset));
                }
            }
            let mut mutator = document.mutate();
            if mutator.node_has_parent(self.0) {
                mutator.remove_node(self.0);
            }
            drop(mutator);
            for (id, offset) in scrolled {
                if let Some(node) = document.get_node_mut(id) {
                    *node.scroll_offset_mut() = offset;
                }
            }
            // blitz-dom let go of the widgets of what was taken out: each
            // is made again, to go with its element.
            let shared = shared();
            let mut pending = vec![self.0];
            while let Some(id) = pending.pop() {
                let Some(node) = document.get_node(id) else {
                    continue;
                };
                pending.extend(node.children.iter().copied());
                let maker = shared.widgets.borrow().get(&id).cloned();
                if let Some(maker) = maker {
                    document.set_custom_widget(id, maker());
                }
            }
        });
        self
    }

    /// Has the focus, when it is on the element or inside it, on the same
    /// node again once the document is next laid out, unless a focus is
    /// asked for by then: for an element about to be
    /// [`detach`](Self::detach)ed and put back, which takes the focus
    /// blitz-dom had in it away. (blitz-dom focuses nothing that is not
    /// in the document by then.)
    pub fn keep_focus(self) -> Self {
        write(move |document| {
            let shared = shared();
            if shared.focus.get().is_some() {
                return;
            }
            let Some(focused) = document.get_focussed_node_id() else {
                return;
            };
            if inside(document, self.0, Some(focused)) {
                shared.focus.set(Some(Focus {
                    element: focused,
                    within: false,
                    asked: None,
                }));
            }
        });
        self
    }

    /// Takes the element out for good, with everything inside it.
    pub fn remove(self) {
        write(move |document| drop_node(&shared(), document, self.0));
    }

    /// Has the input method on while this element has the focus, told that
    /// the text is of the kind `purpose`, with its candidates by `area`:
    /// for an element that takes text and is not a text field (a
    /// terminal). blitz-dom turns the input method on for its own text
    /// fields only. What is composed arrives as `composition` events.
    pub fn takes_text(
        self,
        purpose: InputPurpose,
        area: impl Fn() -> Option<(f32, f32, f32, f32)> + 'static,
    ) -> Self {
        let target = TextTarget {
            purpose,
            area: Box::new(area),
            taking: None,
        };
        (shared().text_targets.borrow_mut()).insert(self.0, target);
        self
    }

    /// Has an element that takes text ([`takes_text`](Self::takes_text))
    /// take it only while `taking`, asked after each layout: the input
    /// method is off otherwise.
    pub fn takes_text_while(self, taking: impl Fn() -> bool + 'static) -> Self {
        if let Some(target) = shared().text_targets.borrow_mut().get_mut(&self.0) {
            target.taking = Some(Box::new(taking));
        }
        self
    }

    /// Runs `handler` with what is pasted while this element has the
    /// focus. blitz-dom gives a paste to its own text fields only.
    pub fn on_paste(self, handler: impl Fn(&str) + 'static) -> Self {
        (shared().pastes.borrow_mut()).insert(self.0, Rc::new(handler));
        self
    }

    /// Runs `handler` with an image pasted while this element or something
    /// inside it has the focus. Where the focus is in such an element, the
    /// shell asks the clipboard for an image in place of its text, and
    /// hands it here alone: a paste where the clipboard has no image is
    /// the text's, as it was.
    pub fn on_paste_image(self, handler: impl Fn(&PastedImage) + 'static) -> Self {
        (shared().images.borrow_mut()).insert(self.0, Rc::new(handler));
        self
    }

    /// Runs `handler` with the element's width and height (its border
    /// box) after the first layout it is in and after each that changed
    /// them, before the frame is painted: a handler that changes what is
    /// shown asks for the layout again ([`relayout`](crate::relayout)).
    pub fn on_resize(self, handler: impl Fn(f32, f32) + 'static) -> Self {
        with_document(|document| document.observe_resize(self.0));
        self.on("resize", move |event| {
            if let DomEventData::Resize(size) = &event.data {
                handler(size.border_box_width, size.border_box_height);
            }
        })
    }

    /// Hands the element's box to the widget `make` makes, which paints
    /// it itself: the place for content the document does not describe (a
    /// terminal's grid). The widget is made again when the element is put
    /// somewhere else, so what it keeps is what it can make again.
    pub fn widget<W: blitz_dom::Widget + 'static>(self, make: impl Fn() -> W + 'static) -> Self {
        let make: crate::shared::WidgetMaker = Rc::new(move || Box::new(make()));
        with_document(|document| document.set_custom_widget(self.0, make()));
        shared().widgets.borrow_mut().insert(self.0, make);
        self
    }

    /// Runs `handler` for the DOM event `event` (`click`, `keydown`, ...)
    /// that reaches this element.
    pub fn on(self, event: &'static str, handler: impl Fn(&DomEvent) + 'static) -> Self {
        let shared = shared();
        self.hearing(&shared.handlers, event, handler)
    }

    /// Runs `handler` for the DOM event `event` on its way in to an
    /// element inside this one, before that element's own handlers: an
    /// outer element's say over what its contents get to hear (a shell's
    /// chords over a terminal's keys). [`stop_propagation`] from it keeps
    /// the event from everything further in.
    ///
    /// blitz-dom runs handlers from the target outwards only; it hands the
    /// whole path over at once, and this layer walks it inwards first.
    pub fn on_capture(self, event: &'static str, handler: impl Fn(&DomEvent) + 'static) -> Self {
        let shared = shared();
        self.hearing(&shared.captures, event, handler)
    }

    /// Keeps `handler` for `event` among the handlers `kept` holds by node.
    fn hearing(
        self,
        kept: &Handlers,
        event: &'static str,
        handler: impl Fn(&DomEvent) + 'static,
    ) -> Self {
        let handler: Handler = Rc::new(handler);
        (kept.borrow_mut().entry(self.0).or_default()).push((event, handler));
        self
    }

    /// A child that is there while `shown` says so, built by `view` each
    /// time it appears.
    pub fn when<C: Component + 'static>(
        self,
        shown: impl Fn() -> bool + 'static,
        view: impl Fn() -> C + 'static,
    ) -> Self {
        let shown = Accessor::from(move || if shown() { vec![()] } else { Vec::new() });
        self.children(shown.map_keyed(move |_| view().view()))
    }

    /// Moves keyboard focus here, so that keys reach this element's
    /// handlers, once the document is next laid out. Not at once:
    /// blitz-dom, focusing a node, asks where it is on the page, and
    /// follows boxes that are gone if the node was built or moved since
    /// the last layout.
    pub fn focus(self) -> Self {
        shared().focus.set(Some(Focus {
            element: self.0,
            within: false,
            asked: None,
        }));
        self
    }

    /// [`focus`](Self::focus) for the first thing inside this element that
    /// takes focus: a text field, or an element with a `tabindex`. A focus
    /// already asked for inside this element, not yet carried out, is kept:
    /// it says which of those takes it.
    pub fn focus_within(self) -> Self {
        let asked =
            (shared().focus.get()).and_then(|asked| (!asked.within).then_some(asked.element));
        shared().focus.set(Some(Focus {
            element: self.0,
            within: true,
            asked,
        }));
        self
    }

    /// The element's size as laid out, width and height, following it as
    /// it changes (`ResizeObserver`): nothing before it is laid out. What
    /// changes as it does is laid out again before the frame is painted.
    pub fn size(self) -> Accessor<Option<(f64, f64)>> {
        let (size, set_size) = crate::reactive::signal(None);
        crate::page::each_layout_raw(move |document| {
            let now = (document.get_node(self.0)).map(|node| {
                let size = node.final_layout().size;
                (size.width as f64, size.height as f64)
            });
            if size.with_untracked(|was| *was != now) {
                set_size.set(now);
                crate::frame::relayout();
            }
        });
        size
    }

    /// How many lines a text field's text takes, wrapped ones counted,
    /// following it as it changes: given as [`El::size`] is.
    pub fn lines(self) -> Accessor<Option<u32>> {
        let (lines, set_lines) = crate::reactive::signal(None);
        crate::page::each_layout_raw(move |document| {
            let now = (document.get_node(self.0))
                .and_then(|node| node.element_data()?.text_input_data()?.editor.try_layout())
                .map(|layout| u32::try_from(layout.len()).unwrap_or(u32::MAX));
            if lines.with_untracked(|was| *was != now) {
                set_lines.set(now);
                crate::frame::relayout();
            }
        });
        lines
    }

    /// Whether the focus is on the element itself (`:focus`), as the
    /// focus events say.
    pub fn has_focus(self) -> Accessor<bool> {
        let (on, set_on) = crate::reactive::signal(with_document(|document| {
            document.get_focussed_node_id() == Some(self.0)
        }));
        self.on("focusout", move |_| set_on.set(false))
            .on("focusin", move |event| set_on.set(event.target == self.0));
        on
    }

    /// Whether the focus is on the element or inside it (`:focus-within`),
    /// as the focus events say: it follows the focus as it moves, from a
    /// press or from code.
    pub fn has_focus_within(self) -> Accessor<bool> {
        let (within, set_within) = crate::reactive::signal(with_document(|document| {
            inside(document, self.0, document.get_focussed_node_id())
        }));
        // (Moved inside, the focus leaves and comes back in turn.)
        self.on("focusout", move |_| set_within.set(false))
            .on("focusin", move |_| set_within.set(true));
        within
    }
}

/// Elements that follow a list (of those [`Accessor::map_keyed`] made,
/// which are kept; others are made anew each time), put just before a
/// marker of the list's place among its parent's children, whatever else
/// the parent holds. An element no longer in the list is let go of.
impl Children for Accessor<Vec<El>> {
    fn put(self, parent: El) {
        let marker = with_document(|document| {
            let mut mutator = document.mutate();
            let marker = mutator.create_comment_node("each");
            mutator.append_children(parent.0, &[marker]);
            marker
        });
        self.follow(move |ran| {
            let ids =
                |elements: &[El]| elements.iter().map(|element| element.0).collect::<Vec<_>>();
            let (order, built) = (ids(&ran.order), ids(&ran.built));
            let appended = order.ends_with(&built);
            with_document(|document| {
                for gone in ran.gone {
                    drop_node(&shared(), document, gone.0);
                }
                let mut mutator = document.mutate();
                let put = if ran.moved || !appended {
                    // Put in order again, each before the marker.
                    mutator.insert_nodes_before(marker, &order);
                    &order
                } else {
                    if !built.is_empty() {
                        mutator.insert_nodes_before(marker, &built);
                    }
                    &built
                };
                drop(mutator);
                put_on_page(document, put);
            });
        });
    }
}

/// Puts `text` on the clipboard.
pub fn copy(text: String) {
    write(move |document| {
        let _ = document.shell_provider.set_clipboard_text(text);
    });
}

/// From [`each_layout`](crate::each_layout) work: tells the window the
/// pointer's shape again, the `cursor` of what is under it having changed.
/// blitz-dom tells it only as the pointer comes over something else.
pub fn cursor_changed() {
    write(|document| {
        document.shell_provider.set_cursor(document.get_cursor());
    });
}

/// Asks for the clipboard's text, which arrives as a paste.
pub fn request_paste() {
    write(|document| {
        let _ = document.shell_provider.request_clipboard_text();
    });
}

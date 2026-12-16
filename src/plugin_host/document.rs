//! The document's interface a plugin imports, what follows what is laid
//! out, and the events told to the plugin.

use super::*;

/// The DOM events a plugin may listen for: every one the layer
/// dispatches, by the names it keeps (`composition` an input method's).
pub(super) const EVENTS: &[&str] = &[
    "pointermove",
    "pointerdown",
    "pointerup",
    "pointercancel",
    "gotpointercapture",
    "lostpointercapture",
    "pointerenter",
    "pointerleave",
    "pointerover",
    "pointerout",
    "mousemove",
    "mousedown",
    "mouseup",
    "mouseenter",
    "mouseleave",
    "mouseover",
    "mouseout",
    "touchstart",
    "touchmove",
    "touchend",
    "touchcancel",
    "scroll",
    "wheel",
    "resize",
    "click",
    "contextmenu",
    "dblclick",
    "keypress",
    "keydown",
    "keyup",
    "input",
    "composition",
    "focus",
    "blur",
    "focusin",
    "focusout",
    "dragenter",
    "dragover",
    "dragleave",
    "drop",
];

impl Host for State {
    fn create_element(&mut self, tag: String) -> wasmtime::Result<u64> {
        self.made(|| el(&tag).0)
    }

    fn create_element_ns(
        &mut self,
        namespace: String,
        qualified_name: String,
    ) -> wasmtime::Result<u64> {
        self.made(|| host::create_element_ns(&namespace, &qualified_name))
    }

    fn create_text(&mut self, text: String) -> wasmtime::Result<u64> {
        self.made(|| host::create_text(&text))
    }

    fn create_comment(&mut self, text: String) -> wasmtime::Result<u64> {
        self.made(|| host::create_comment(&text))
    }

    fn set_attribute(&mut self, node: u64, name: String, value: String) -> wasmtime::Result<()> {
        El(self.change(node)?).attr(&name, &value);
        Ok(())
    }

    fn set_style(&mut self, node: u64, property: String, value: String) -> wasmtime::Result<()> {
        host::set_style(self.change(node)?, &property, &value);
        Ok(())
    }

    fn adopt_sheet(&mut self, id: String, css: String) -> wasmtime::Result<()> {
        self.viewed()?;
        host::adopt_sheet(&id, &css);
        Ok(())
    }

    fn change_classes(&mut self, node: u64, remove: String, add: String) -> wasmtime::Result<()> {
        host::change_classes(self.change(node)?, &remove, &add);
        Ok(())
    }

    fn set_text(&mut self, node: u64, text: String) -> wasmtime::Result<()> {
        host::set_text(self.change(node)?, &text);
        Ok(())
    }

    fn append(&mut self, parent: u64, child: u64) -> wasmtime::Result<()> {
        host::append(self.change(parent)?, self.own(child)?);
        Ok(())
    }

    fn insert_before(&mut self, marker: u64, nodes: Vec<u64>) -> wasmtime::Result<()> {
        let marker = self.change(marker)?;
        let nodes = (nodes.into_iter())
            .map(|node| self.own(node))
            .collect::<wasmtime::Result<Vec<_>>>()?;
        host::insert_before(marker, &nodes);
        Ok(())
    }

    fn remove(&mut self, node: u64) -> wasmtime::Result<Vec<u64>> {
        let gone = host::remove(self.own(node)?);
        for node in &gone {
            self.owned.remove(node);
            if self.cursored.remove(node) {
                self.ask(Asked::SetCursor(*node, None));
            }
            if let Some(drawing) = self.drawn.remove(node) {
                self.ask(Asked::EndDrawing(drawing));
            }
        }
        Ok(gone.into_iter().map(|node| node.as_u64()).collect())
    }

    fn detach(&mut self, node: u64) -> wasmtime::Result<()> {
        El(self.own(node)?).detach();
        Ok(())
    }

    fn scroll_to(&mut self, node: u64, x: f64, y: f64) -> wasmtime::Result<()> {
        El(self.own(node)?).scroll_to(x, y);
        Ok(())
    }

    fn scroll_by(&mut self, node: u64, x: f64, y: f64) -> wasmtime::Result<()> {
        El(self.own(node)?).scroll_by(x, y);
        Ok(())
    }

    fn scroll_into_view(&mut self, node: u64) -> wasmtime::Result<()> {
        El(self.own(node)?).scroll_into_view();
        Ok(())
    }

    fn set_value(&mut self, node: u64, text: String) -> wasmtime::Result<()> {
        El(self.own(node)?).set_value(&text);
        Ok(())
    }

    fn focus(&mut self, node: u64, within: bool) -> wasmtime::Result<()> {
        let element = El(self.own(node)?);
        if within {
            element.focus_within();
        } else {
            element.focus();
        }
        Ok(())
    }

    fn listen(&mut self, node: u64, event: String, capture: bool) -> wasmtime::Result<()> {
        let element = El(self.own(node)?);
        // The document's events, and the host's own: an image pasted
        // (`horizon_ui::image_paste`).
        let known = |event: &str| -> Option<&'static str> {
            if event == horizon_ui::image_paste::EVENT {
                return Some(horizon_ui::image_paste::EVENT);
            }
            (EVENTS.iter()).find(|known| **known == event).copied()
        };
        let Some(event) = known(&event) else {
            // (An event that does not cross: the plugin never hears it.)
            return Ok(());
        };
        (self.left.lock().unwrap().listens).push((element.0, event, capture));
        Ok(())
    }

    fn capture_pointer(&mut self, node: u64) -> wasmtime::Result<()> {
        capture_pointer(El(self.own(node)?));
        Ok(())
    }

    fn relayout(&mut self) -> wasmtime::Result<()> {
        self.viewed()?;
        relayout();
        Ok(())
    }

    fn effects_wait(&mut self) -> wasmtime::Result<()> {
        self.viewed()?;
        self.left.lock().unwrap().effects_wait = true;
        Ok(())
    }

    fn layout_work(&mut self, any: bool) -> wasmtime::Result<()> {
        self.viewed()?;
        self.left.lock().unwrap().layout_work = Some(any);
        Ok(())
    }

    fn bounds_of(&mut self, node: u64) -> wasmtime::Result<Option<Bounds>> {
        let element = El(self.own(node)?);
        Ok(host::lent(|page| page.bounds(element))
            .flatten()
            .map(|bounds| Bounds {
                x: bounds.x,
                y: bounds.y,
                width: bounds.width,
                height: bounds.height,
            }))
    }

    fn under(&mut self, x: f32, y: f32) -> wasmtime::Result<Vec<u64>> {
        let under = host::lent(|page| page.under(x, y)).unwrap_or_default();
        Ok((under.into_iter())
            .filter(|element| self.owned.contains(&element.0))
            .map(|element| element.0.as_u64())
            .collect())
    }

    fn has_focus(&mut self, node: u64) -> wasmtime::Result<bool> {
        let element = El(self.own(node)?);
        Ok(host::lent(|page| page.has_focus(element)).unwrap_or(false))
    }

    fn has_focus_within(&mut self, node: u64) -> wasmtime::Result<bool> {
        let element = El(self.own(node)?);
        Ok(host::lent(|page| page.has_focus_within(element)).unwrap_or(false))
    }

    // (A node a state named may be gone by when it is asked about, the
    // page drawn again since: one not the plugin's has no attribute and
    // contains nothing.)
    fn attribute(&mut self, node: u64, name: String) -> wasmtime::Result<Option<String>> {
        let Ok(element) = self.own(node) else {
            return Ok(None);
        };
        Ok(host::lent(|page| page.attribute(El(element), &name)).flatten())
    }

    fn contains(&mut self, ancestor: u64, node: u64) -> wasmtime::Result<bool> {
        let (Ok(ancestor), Ok(element)) = (self.own(ancestor), self.own(node)) else {
            return Ok(false);
        };
        Ok(host::lent(|page| page.contains(El(ancestor), El(element))).unwrap_or(false))
    }
}

/// What is laid out of a node, two lengths: its size, or how far it is
/// scrolled and can be (`document.size`, `document.scrolled`).
type Measured = Option<(f64, f64)>;

/// What a plugin follows of the page as laid out, each with its feed:
/// told after each layout.
#[derive(Clone, Default)]
pub(super) struct LaidOut(Arc<Mutex<Vec<Box<dyn Follow>>>>);

/// One state read from the page as laid out.
trait Follow: Send {
    /// Reads it from `page` into its feed: whether it changed.
    fn tell(&self, page: &horizon_ui::Page) -> bool;
    /// Whether a stream of it is still held.
    fn followed(&self) -> bool;
}

struct Followed<T> {
    read: Box<dyn Fn(&horizon_ui::Page) -> T + Send>,
    feed: Arc<crate::host_state::Feed<T>>,
}

impl<T> Follow for Followed<T>
where
    T: Clone + PartialEq + Lower + Lift + Send + Sync + 'static,
{
    fn tell(&self, page: &horizon_ui::Page) -> bool {
        self.feed.set((self.read)(page))
    }

    fn followed(&self) -> bool {
        self.feed.followers() > 0
    }
}

impl LaidOut {
    /// Tells each what `page` has laid out, letting go of those no stream
    /// follows any more: whether one changed.
    pub(super) fn tell(&self, page: &horizon_ui::Page) -> bool {
        let mut followed = self.0.lock().unwrap();
        followed.retain(|followed| followed.followed());
        let mut changed = false;
        for followed in followed.iter() {
            changed |= followed.tell(page);
        }
        changed
    }
}

/// What `read` reads of the page, a state followed after each layout:
/// `none` until the page is laid out with it followed.
pub(super) fn follow_laid_out<T, D>(
    mut host: wasmtime::component::Access<'_, D, HasSelf<State>>,
    none: T,
    read: impl Fn(&horizon_ui::Page) -> T + Send + 'static,
) -> wasmtime::Result<(T, StreamReader<T>)>
where
    T: Clone + PartialEq + Lower + Lift + Send + Sync + 'static,
{
    let now = host::lent(&read).unwrap_or(none);
    let feed = Arc::new(crate::host_state::Feed::new(now));
    (host.get().laid_out.0.lock().unwrap()).push(Box::new(Followed {
        read: Box::new(read),
        feed: feed.clone(),
    }));
    feed.given(&mut host)
}

/// `measure` of the plugin's `node`, followed after each layout.
fn follow_node<T, D>(
    mut host: wasmtime::component::Access<'_, D, HasSelf<State>>,
    node: u64,
    measure: fn(&horizon_ui::Page, El) -> Option<T>,
) -> wasmtime::Result<(Option<T>, StreamReader<Option<T>>)>
where
    Option<T>: Clone + PartialEq + Lower + Lift + Send + Sync + 'static,
{
    let node = El(host.get().own(node)?);
    follow_laid_out(host, None, move |page| measure(page, node))
}

impl<T: Send> super::horizon::ui::document::HostWithStore<T> for HasSelf<State> {
    fn size(
        host: wasmtime::component::Access<'_, T, Self>,
        node: u64,
    ) -> wasmtime::Result<(Measured, StreamReader<Measured>)> {
        follow_node(host, node, |page, node| page.size(node))
    }

    fn scrolled(
        host: wasmtime::component::Access<'_, T, Self>,
        node: u64,
    ) -> wasmtime::Result<(Measured, StreamReader<Measured>)> {
        follow_node(host, node, |page, node| page.scrolled(node))
    }

    fn lines(
        host: wasmtime::component::Access<'_, T, Self>,
        node: u64,
    ) -> wasmtime::Result<(Option<u32>, StreamReader<Option<u32>>)> {
        follow_node(host, node, |page, node| {
            (page.lines(node)).map(|lines| u32::try_from(lines).unwrap_or(u32::MAX))
        })
    }

    fn selection(
        mut host: wasmtime::component::Access<'_, T, Self>,
    ) -> wasmtime::Result<(Vec<Selected>, StreamReader<Vec<Selected>>)> {
        // (What is selected in another view's elements is not this
        // plugin's to hear of.)
        let owned = host.get().owned.clone();
        follow_laid_out(host, Vec::new(), move |page| {
            (page.selection().into_iter())
                .filter(|(element, ..)| owned.contains(&element.0))
                .filter_map(|(element, start, end)| {
                    Some(Selected {
                        node: element.0.as_u64(),
                        text: page.inline_text(element)?,
                        start: u32::try_from(start).ok()?,
                        end: u32::try_from(end).ok()?,
                    })
                })
                .collect()
        })
    }
}

/// What crosses of an event's payload.
pub(super) fn payload(event: &DomEvent) -> EventData {
    use horizon_ui::blitz_traits::events::{
        BlitzImeEvent, BlitzPointerEvent, BlitzWheelDelta, BlitzWheelPhase, BlitzWheelSource,
        PointerCoords,
    };
    use keyboard_types::Location;
    let coords = |coords: &PointerCoords, element: (f32, f32)| dispatched::Coords {
        page_x: coords.page_x,
        page_y: coords.page_y,
        client_x: coords.client_x,
        client_y: coords.client_y,
        screen_x: coords.screen_x,
        screen_y: coords.screen_y,
        element_x: element.0,
        element_y: element.1,
    };
    let pointer = |pointer: &BlitzPointerEvent| {
        EventData::Pointer(dispatched::PointerEvent {
            id: pointer.id.as_i32(),
            primary: pointer.is_primary,
            at: coords(&pointer.coords, (pointer.element.x, pointer.element.y)),
            button: pointer.button as u8,
            buttons: pointer.buttons.bits(),
            modifiers: pointer.mods.bits(),
            pressure: pointer.details.pressure,
            tangential_pressure: pointer.details.tangential_pressure,
            tilt_x: pointer.details.tilt_x,
            tilt_y: pointer.details.tilt_y,
            twist: pointer.details.twist,
            altitude: pointer.details.altitude,
            azimuth: pointer.details.azimuth,
        })
    };
    let bytes = |count: usize| u32::try_from(count).unwrap_or(u32::MAX);
    match &event.data {
        DomEventData::KeyDown(key) | DomEventData::KeyUp(key) | DomEventData::KeyPress(key) => {
            let (named, character) = match &key.key {
                Key::Named(named) => (Some(named.to_string()), None),
                Key::Character(character) => (None, Some(character.clone())),
            };
            EventData::Key(dispatched::KeyEvent {
                named,
                character,
                code: key.code.to_string(),
                location: match key.location {
                    Location::Left => dispatched::KeyLocation::Left,
                    Location::Right => dispatched::KeyLocation::Right,
                    Location::Numpad => dispatched::KeyLocation::Numpad,
                    _ => dispatched::KeyLocation::Standard,
                },
                modifiers: key.modifiers.bits(),
                repeat: key.is_auto_repeating,
                composing: key.is_composing,
                text: key.text.as_ref().map(ToString::to_string),
            })
        }
        DomEventData::Input(input) => EventData::Input(input.value.clone()),
        DomEventData::PointerMove(event)
        | DomEventData::PointerDown(event)
        | DomEventData::PointerUp(event)
        | DomEventData::PointerCancel(event)
        | DomEventData::GotPointerCapture(event)
        | DomEventData::LostPointerCapture(event)
        | DomEventData::PointerEnter(event)
        | DomEventData::PointerLeave(event)
        | DomEventData::PointerOver(event)
        | DomEventData::PointerOut(event)
        | DomEventData::MouseMove(event)
        | DomEventData::MouseDown(event)
        | DomEventData::MouseUp(event)
        | DomEventData::MouseEnter(event)
        | DomEventData::MouseLeave(event)
        | DomEventData::MouseOver(event)
        | DomEventData::MouseOut(event)
        | DomEventData::TouchStart(event)
        | DomEventData::TouchMove(event)
        | DomEventData::TouchEnd(event)
        | DomEventData::TouchCancel(event)
        | DomEventData::Click(event)
        | DomEventData::ContextMenu(event)
        | DomEventData::DoubleClick(event) => pointer(event),
        DomEventData::Wheel(wheel) => EventData::Wheel(dispatched::WheelEvent {
            delta: match wheel.delta {
                BlitzWheelDelta::Lines(x, y) => dispatched::WheelDelta::Lines((x, y)),
                BlitzWheelDelta::Pixels(x, y) => dispatched::WheelDelta::Pixels((x, y)),
            },
            phase: match wheel.phase {
                BlitzWheelPhase::Started => dispatched::WheelPhase::Started,
                BlitzWheelPhase::Moved => dispatched::WheelPhase::Moved,
                BlitzWheelPhase::Ended => dispatched::WheelPhase::Ended,
                BlitzWheelPhase::Cancelled => dispatched::WheelPhase::Cancelled,
            },
            source: match wheel.source {
                BlitzWheelSource::Unknown => dispatched::WheelSource::Unknown,
                BlitzWheelSource::Wheel => dispatched::WheelSource::Wheel,
                BlitzWheelSource::Finger => dispatched::WheelSource::Finger,
                BlitzWheelSource::Momentum => dispatched::WheelSource::Momentum,
            },
            at: coords(&wheel.coords, (wheel.element.x, wheel.element.y)),
            buttons: wheel.buttons.bits(),
            modifiers: wheel.mods.bits(),
        }),
        DomEventData::Scroll(scroll) | DomEventData::ScrollEnd(scroll) => {
            EventData::Scroll(dispatched::ScrollEvent {
                top: scroll.scroll_top,
                left: scroll.scroll_left,
                width: scroll.scroll_width,
                height: scroll.scroll_height,
                client_width: scroll.client_width,
                client_height: scroll.client_height,
            })
        }
        DomEventData::Resize(resize) => EventData::Resize(dispatched::ResizeEvent {
            border_width: resize.border_box_width,
            border_height: resize.border_box_height,
            content_width: resize.content_box_width,
            content_height: resize.content_box_height,
        }),
        DomEventData::Ime(ime) => EventData::Ime(match ime {
            BlitzImeEvent::Enabled => dispatched::ImeEvent::Enabled,
            BlitzImeEvent::Preedit(text, cursor) => dispatched::ImeEvent::Preedit((
                text.clone(),
                cursor.map(|(start, end)| (bytes(start), bytes(end))),
            )),
            BlitzImeEvent::Commit(text) => dispatched::ImeEvent::Commit(text.clone()),
            BlitzImeEvent::DeleteSurrounding {
                before_bytes,
                after_bytes,
            } => {
                dispatched::ImeEvent::DeleteSurrounding((bytes(*before_bytes), bytes(*after_bytes)))
            }
            BlitzImeEvent::Disabled => dispatched::ImeEvent::Disabled,
        }),
        DomEventData::DragEnter(drag)
        | DomEventData::DragOver(drag)
        | DomEventData::DragLeave(drag)
        | DomEventData::Drop(drag) => {
            let carried = drag.data_transfer();
            let types = carried.types();
            let strings = (types.iter())
                .filter_map(|format| Some((format.clone(), carried.get_data(format)?)))
                .collect();
            let files = (carried.files())
                .map(|path| path.to_string_lossy().into_owned())
                .collect();
            EventData::Drag(dispatched::DragEvent {
                at: coords(&drag.coords, (drag.element.x, drag.element.y)),
                button: drag.button as u8,
                buttons: drag.buttons.bits(),
                modifiers: drag.mods.bits(),
                types,
                strings,
                files,
            })
        }
        DomEventData::Focus(_)
        | DomEventData::Blur(_)
        | DomEventData::FocusIn(_)
        | DomEventData::FocusOut(_) => EventData::Focus,
        DomEventData::AppleStandardKeybinding(selector) => {
            EventData::Keybinding(selector.to_string())
        }
    }
}

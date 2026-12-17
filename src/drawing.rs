//! An element of an extension's view that a program draws
//! (`horizon:ui/drawing`): the program, a process the extension started,
//! writes the draw commands of each picture (`horizon_drawing`) to its
//! standard output, and what the element's person does to it is written to
//! its standard input. Neither passes through the extension, but for the
//! words the two have for each other.
//!
//! The program's output is read and decoded on a thread of its own, which
//! keeps the newest picture and wakes the page; the element's widget gives
//! the picture's commands to the scene the page is painted into, and tells
//! the program, which waits for it with its next: no picture is drawn that
//! nobody sees, and none is left to be read before the newest.

use std::cell::{Cell, RefCell};
use std::io::Read;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use horizon_drawing::{
    FromProgram, Ime, Key, Pointer, PointerKind, Receiving, ToProgram, Turned, Wheel,
};
use horizon_ui::blitz_traits::events::{
    BlitzImeEvent, BlitzKeyEvent, BlitzPointerEvent, BlitzWheelDelta, BlitzWheelSource,
    DomEventData, MouseEventButton,
};
use horizon_ui::{
    El, InputPurpose, Owner, capture_pointer, copy, cursor_changed, each_effects, each_layout,
    prevent_default, request_paste,
};
use kurbo::{Affine, Rect};
use tokio::sync::mpsc::{UnboundedSender, WeakUnboundedSender};

use crate::process::Output;
use crate::wake::Wake;

/// What writes to the program, for as long as the extension holds the
/// process: an element does not keep it running.
pub type ToInput = WeakUnboundedSender<Option<Vec<u8>>>;

/// Writes `message` to the program, if it is there.
pub fn tell(input: &ToInput, message: &ToProgram) {
    if let Some(input) = input.upgrade() {
        let _ = input.send(Some(horizon_drawing::encoded(message)));
    }
}

/// What the program has said that the page has not done yet.
#[derive(Default)]
struct Said {
    cursor: Option<Option<String>>,
    copied: Option<String>,
    wants_paste: bool,
}

/// The newest picture, and whether it is still to be painted.
#[derive(Default)]
struct Newest {
    scene: anyrender::Scene,
    unpainted: bool,
}

/// What the reading thread and the element share.
#[derive(Default)]
struct Shown {
    picture: Mutex<Newest>,
    /// Whether the element is on the page, as it was last laid out.
    on_the_page: AtomicBool,
    /// Where text is being edited, in the element's CSS pixels.
    edited_at: Mutex<Option<[f32; 4]>>,
    said: Mutex<Said>,
}

/// The program's output as it comes, read as a file is.
struct Reading {
    output: Output,
    bytes: std::io::Cursor<Vec<u8>>,
}

impl Read for Reading {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        loop {
            match self.bytes.read(into)? {
                0 if !into.is_empty() => match self.output.blocking_recv() {
                    Some(bytes) => self.bytes = std::io::Cursor::new(bytes),
                    None => return Ok(0),
                },
                read => return Ok(read),
            }
        }
    }
}

/// Takes in what the program says until it ends, or says what is no
/// message.
fn take_in(output: Output, shown: &Shown, told: &UnboundedSender<String>, wake: &Wake) {
    let mut from = Reading {
        output,
        bytes: Default::default(),
    };
    let mut receiving = Receiving::default();
    loop {
        let message = match horizon_drawing::read(&mut from) {
            Ok(Some(message)) => message,
            Ok(None) => return,
            Err(error) => {
                eprintln!("horizon: a program that draws an element: {error}");
                return;
            }
        };
        match message {
            FromProgram::Font { id, bytes } => {
                receiving.font(id, bytes);
                continue;
            }
            FromProgram::Image {
                id,
                format,
                alpha,
                width,
                height,
                bytes,
            } => {
                receiving.image(id, format, alpha, (width, height), bytes);
                continue;
            }
            FromProgram::ForgetImages => {
                receiving.forget_images();
                continue;
            }
            FromProgram::Picture { commands } => {
                let scene = receiving.scene(commands);
                *shown.picture.lock().unwrap() = Newest {
                    scene,
                    unpainted: true,
                };
            }
            FromProgram::Cursor(cursor) => shown.said.lock().unwrap().cursor = Some(cursor),
            FromProgram::EditedAt(area) => *shown.edited_at.lock().unwrap() = area,
            FromProgram::Copy(text) => shown.said.lock().unwrap().copied = Some(text),
            FromProgram::WantsPaste => shown.said.lock().unwrap().wants_paste = true,
            // (The extension's own task wakes for it.)
            FromProgram::Told(words) => {
                let _ = told.send(words);
                continue;
            }
        }
        wake.wake();
    }
}

/// Paints the newest picture in the element's box.
struct Picture {
    shown: Arc<Shown>,
    input: ToInput,
}

impl horizon_ui::blitz_dom::Widget for Picture {
    fn paint(
        &mut self,
        _: &mut dyn anyrender::RenderContext,
        _: &horizon_ui::blitz_dom::node::ComputedStyles,
        width: u32,
        height: u32,
        _: f64,
    ) -> anyrender::Scene {
        use anyrender::PaintScene;
        let mut scene = anyrender::Scene::new();
        // (A picture of the size the element was is there until the
        // program has drawn the one it is.)
        let whole = Rect::new(0., 0., f64::from(width), f64::from(height));
        scene.push_clip_layer(peniko::Fill::NonZero, Affine::IDENTITY, &whole);
        let mut picture = self.shown.picture.lock().unwrap();
        scene.commands.extend_from_slice(&picture.scene.commands);
        scene.pop_layer();
        // (Blitz has a widget paint also while its element is off the
        // page, in a tab that is not shown.)
        if self.shown.on_the_page.load(Ordering::Relaxed) && std::mem::take(&mut picture.unpainted)
        {
            tell(&self.input, &ToProgram::Painted);
        }
        scene
    }
}

/// What the element's handlers share.
struct Element {
    input: ToInput,
    shown: Arc<Shown>,
    /// Where the element is on the page.
    origin: Cell<(f64, f64)>,
    /// What the program was last told of its size and of the focus.
    size: Cell<Option<(u32, u32, f32)>>,
    focused: Cell<bool>,
    /// What the input method composes.
    composing: Cell<bool>,
    /// Whether its person did something a paste may follow from: the
    /// clipboard is not read for a program otherwise.
    may_paste: Cell<bool>,
    /// Whether the pointer's shape has changed since the last layout.
    cursor_changed: Cell<bool>,
}

impl Element {
    fn tell(&self, message: &ToProgram) {
        tell(&self.input, message);
    }

    fn pointer(&self, kind: PointerKind, pointer: &BlitzPointerEvent) {
        let (left, top) = self.origin.get();
        self.tell(&ToProgram::Pointer(Pointer {
            kind,
            x: pointer.coords.page_x - left as f32,
            y: pointer.coords.page_y - top as f32,
            button: pointer.button as u8,
            buttons: pointer.buttons.bits(),
            modifiers: pointer.mods.bits(),
        }));
    }

    fn key(&self, down: bool, key: &BlitzKeyEvent) {
        self.tell(&ToProgram::Key(Key {
            down,
            key: key.key.to_string(),
            code: key.code.to_string(),
            modifiers: key.modifiers.bits(),
            repeat: key.is_auto_repeating,
            text: key.text.as_ref().map(ToString::to_string),
        }));
    }
}

/// An element a program draws: let go of, what was done for it with each
/// frame is done no more.
pub struct Drawn(Owner);

impl Drop for Drawn {
    fn drop(&mut self) {
        self.0.cleanup();
    }
}

/// Has the program that writes `output` and reads `input` draw `element`,
/// its words to the extension going to `told`.
pub fn draw(
    element: El,
    input: ToInput,
    output: Output,
    told: UnboundedSender<String>,
    wake: Wake,
) -> Drawn {
    let shown = Arc::new(Shown::default());
    let taken = shown.clone();
    std::thread::spawn(move || take_in(output, &taken, &told, &wake));
    let state = Rc::new(Element {
        input,
        shown: shown.clone(),
        origin: Cell::default(),
        size: Cell::default(),
        focused: Cell::default(),
        composing: Cell::default(),
        may_paste: Cell::default(),
        cursor_changed: Cell::default(),
    });
    hear(element, &state);
    let input = state.input.clone();
    element.widget(move || Picture {
        shown: shown.clone(),
        input: input.clone(),
    });

    let owner = Owner::new();
    owner.with(|| {
        let laid_out = state.clone();
        each_layout(move |page| {
            if laid_out.cursor_changed.take() {
                cursor_changed();
            }
            let on_the_page = page.bounds(element).is_some();
            (laid_out.shown.on_the_page).store(on_the_page, Ordering::Relaxed);
            // (Whether the window has the desktop's focus is asked with
            // each layout, as a terminal's is.)
            let focused = page.has_focus(element) && crate::window::active();
            if focused != laid_out.focused.replace(focused) {
                // (What an input method says from here on goes elsewhere,
                // that it composes no more too.)
                if !focused && laid_out.composing.take() {
                    laid_out.tell(&ToProgram::Ime(Ime::Disabled));
                }
                laid_out.tell(&ToProgram::Focus(focused));
            }
            if let Some(origin) = page.painted_at(element) {
                laid_out.origin.set(origin);
            }
            let Some((width, height)) = page.size(element) else {
                return;
            };
            let scale = page.scale();
            let pixels = |length: f64| (length * scale).round() as u32;
            let size = (pixels(width), pixels(height), scale as f32);
            if size.0 > 0 && size.1 > 0 && laid_out.size.replace(Some(size)) != Some(size) {
                laid_out.tell(&ToProgram::Shown {
                    width: size.0,
                    height: size.1,
                    scale: size.2,
                });
            }
        });
        let cursor = RefCell::new(None);
        each_effects(move || {
            let said = std::mem::take(&mut *state.shown.said.lock().unwrap());
            if let Some(now) = said.cursor
                && now != *cursor.borrow()
            {
                element.style("cursor", now.clone().unwrap_or_default());
                cursor.replace(now);
                state.cursor_changed.set(true);
            }
            // The clipboard is the element's while it has the focus.
            if !state.focused.get() {
                return;
            }
            if let Some(text) = said.copied {
                copy(text);
            }
            if said.wants_paste && state.may_paste.replace(false) {
                request_paste();
            }
        });
    });
    Drawn(owner)
}

/// Has the program told what `element`'s person does to it.
fn hear(element: El, state: &Rc<Element>) {
    for (event, kind) in [
        ("pointermove", PointerKind::Move),
        ("pointerdown", PointerKind::Down),
        ("pointerup", PointerKind::Up),
        ("pointercancel", PointerKind::Cancel),
        ("pointerleave", PointerKind::Leave),
    ] {
        let state = state.clone();
        element.on(event, move |event| {
            let (DomEventData::PointerMove(pointer)
            | DomEventData::PointerDown(pointer)
            | DomEventData::PointerUp(pointer)
            | DomEventData::PointerCancel(pointer)
            | DomEventData::PointerLeave(pointer)) = &event.data
            else {
                return;
            };
            // (A right-click is the pane's context menu's.)
            if pointer.button == MouseEventButton::Secondary {
                return;
            }
            if kind == PointerKind::Down {
                state.may_paste.set(true);
                // The press is followed out of the element too.
                capture_pointer(element);
            }
            state.pointer(kind, pointer);
        });
    }
    let (turned, pressed, released, composed, pasted, area, taking) = (
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
    );
    element
        .attr("tabindex", "0")
        .on("wheel", move |event| {
            let DomEventData::Wheel(wheel) = &event.data else {
                return;
            };
            let (left, top) = turned.origin.get();
            turned.tell(&ToProgram::Wheel(Wheel {
                by: match wheel.delta {
                    BlitzWheelDelta::Lines(x, y) => Turned::Lines(x, y),
                    BlitzWheelDelta::Pixels(x, y) => Turned::Pixels(x, y),
                },
                momentum: wheel.source == BlitzWheelSource::Momentum,
                x: wheel.coords.page_x - left as f32,
                y: wheel.coords.page_y - top as f32,
                modifiers: wheel.mods.bits(),
            }));
            prevent_default();
        })
        .on("keydown", move |event| {
            let DomEventData::KeyDown(key) = &event.data else {
                return;
            };
            // While the input method composes, the keys are its own.
            if key.is_composing || pressed.composing.get() {
                return;
            }
            pressed.may_paste.set(true);
            pressed.key(true, key);
            // Not the document's Tab to the next element, nor its scroll.
            prevent_default();
        })
        .on("keyup", move |event| {
            if let DomEventData::KeyUp(key) = &event.data {
                released.key(false, key);
            }
        })
        .on("composition", move |event| {
            let DomEventData::Ime(ime) = &event.data else {
                return;
            };
            let ime = match ime {
                BlitzImeEvent::Enabled => Ime::Enabled,
                BlitzImeEvent::Preedit(text, caret) => Ime::Preedit(text.clone(), *caret),
                BlitzImeEvent::Commit(text) => Ime::Commit(text.clone()),
                BlitzImeEvent::DeleteSurrounding {
                    before_bytes,
                    after_bytes,
                } => Ime::DeleteSurrounding {
                    before: *before_bytes,
                    after: *after_bytes,
                },
                BlitzImeEvent::Disabled => Ime::Disabled,
            };
            (composed.composing).set(matches!(&ime, Ime::Preedit(text, _) if !text.is_empty()));
            composed.tell(&ToProgram::Ime(ime));
        })
        .on_paste(move |text| pasted.tell(&ToProgram::Paste(text.to_string())))
        .takes_text(InputPurpose::Normal, move || {
            let area = *area.shown.edited_at.lock().unwrap();
            area.map(|[x, y, width, height]| (x, y, width, height))
        })
        .takes_text_while(move || taking.shown.edited_at.lock().unwrap().is_some());
}

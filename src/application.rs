//! The window's event loop: blitz-shell's application, with what Horizon
//! needs of the window that blitz-shell does not do, from around it rather
//! than from inside it. It is built the way dioxus-native wraps the same
//! application: the window's events and the shell's own are seen here
//! first, and what is not Horizon's goes on to blitz-shell.
//!
//! What it adds:
//!
//! - Each frame is laid out by `horizon-ui` ([`horizon_ui::frame`]), and
//!   painted by [`redraw`] here instead of by blitz-shell's
//!   `View::redraw` -- the first one by [`complete_resume`] instead of by
//!   its `View::complete_resume` -- which lay the document out themselves
//!   just before they paint: the work that follows a layout would come too late, and the
//!   layout `horizon-ui` rounds to the display's pixels would be rounded
//!   to whole CSS pixels again.
//! - The input method is enabled with its cursor area and the kind of text
//!   declared as capabilities ([`InputMethodShell`]), without which winit
//!   discards every cursor area it is told later and never tells the kind.
//! - The window's taking and losing the desktop's focus reaches
//!   [`crate::window`].
//! - The primary selection is set and pasted from ([`crate::primary`]).
//! - A paste asks the clipboard for an image where the focus is in a field
//!   that takes one, and for its text otherwise; the image is handed to
//!   the field it was pasted into, if it is still the focus.
//! - A frame drawn for nothing but a CSS animation is drawn on every
//!   [`crate::window::animation_every_nth_refresh`]th refresh of the
//!   display, not on every one: the whole window is drawn for it. A frame
//!   for anything else is drawn as soon as it is asked for.
//! - A touchpad scroll carries on after the fingers lift
//!   ([`crate::momentum`]), as wheel events sent at each frame until it
//!   has slowed to a stop or something else is done in the window.

use std::any::Any;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::task::{Wake, Waker};
use std::time::{Duration, Instant};

use anyrender::{RenderContext, WindowRenderer};
use anyrender_vello::VelloWindowRenderer;
use blitz_dom::{Document, NodeId};
use blitz_paint::paint_scene;
use blitz_shell::{BlitzApplication, BlitzShellEvent, BlitzShellProvider, BlitzShellProxy, View};
use blitz_shell::{WindowConfig, create_default_event_loop};
use blitz_traits::events::{
    BlitzWheelDelta, BlitzWheelEvent, BlitzWheelSource, UiEvent, UiEventData,
};
use blitz_traits::shell::{ClipboardError, FileDialogFilter, ShellProvider};
use keyboard_types::Modifiers;
use winit::application::ApplicationHandler;
use winit::cursor::CursorIcon;
use winit::data_transfer::{DataTransferSendBuilder, TransferType, TypeHint};
use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event::{MouseScrollDelta, ScrollSource, TouchPhase, WindowEvent};
use winit::event_loop::{ActiveEventLoop, AsyncRequestSerial, ControlFlow};
use winit::window::{
    ImeCapabilities, ImeEnableRequest, ImeHint, ImePurpose, ImeRequest, ImeRequestData, WindowId,
};

use crate::momentum::{Momentum, Step};

type Renderer = VelloWindowRenderer;

/// Opens `document` in a window and runs the event loop until the window
/// closes.
pub fn run(document: Box<dyn Document>) {
    let event_loop = create_default_event_loop();
    let (proxy, events) = BlitzShellProxy::new(event_loop.create_proxy());
    PROXY.set(Some(proxy.clone()));
    crate::primary::connect(set_primary_selection, request_primary_selection);
    let application = Application {
        inner: BlitzApplication::new(proxy, events),
        pending: Some(WindowConfig::new(document, Renderer::new())),
        primary_reads: HashMap::new(),
        image_reads: HashMap::new(),
        animation_frames: HashMap::new(),
        momentum: HashMap::new(),
    };
    event_loop
        .run_app(Box::new(application))
        .expect("the event loop");
}

thread_local! {
    /// What the primary selection is reached through.
    static PROXY: std::cell::RefCell<Option<BlitzShellProxy>> =
        const { std::cell::RefCell::new(None) };
}

/// What Horizon asks of the window, sent as blitz-shell's embedder event.
enum Request {
    SetPrimary(String),
    PastePrimary,
    /// The clipboard's image at a field that takes one, or its text.
    Paste,
}

fn send(request: Request) {
    PROXY.with_borrow(|proxy| {
        if let Some(proxy) = proxy {
            proxy.send_event(BlitzShellEvent::embedder_event(request));
        }
    });
}

fn set_primary_selection(text: String) {
    send(Request::SetPrimary(text));
}

fn request_primary_selection() {
    send(Request::PastePrimary);
}

struct Application {
    inner: BlitzApplication<Renderer>,
    /// The window, until the event loop can make it.
    pending: Option<WindowConfig<Renderer>>,
    /// The primary selection asked for, by the window it is pasted into.
    primary_reads: HashMap<AsyncRequestSerial, WindowId>,
    /// The clipboard's image asked for, by the window it is pasted into and
    /// the field the paste was made in, and when it was asked for.
    image_reads: HashMap<AsyncRequestSerial, ImageRead>,
    /// When each window whose page is animating draws its next frame for
    /// the animation, if nothing has it drawn before then.
    animation_frames: HashMap<WindowId, Instant>,
    /// Each window's touchpad scroll, and what carries on of it.
    momentum: HashMap<WindowId, Momentum>,
}

/// An image asked of the clipboard: the window and the field it was
/// pasted in, the MIME type it was asked for as, and when.
struct ImageRead {
    window_id: WindowId,
    field: NodeId,
    mime_type: String,
    asked: Instant,
}

/// The formats an image is asked for in before any other the clipboard
/// offers, the first first: the ones a view draws.
const PREFERRED: [&str; 4] = ["image/png", "image/jpeg", "image/webp", "image/gif"];

/// How long an image asked for waits for its answer before it is forgotten:
/// the clipboard may never answer one, and the request it was asked for is
/// gone by then.
const READ_LIMIT: Duration = Duration::from_secs(5);

impl Application {
    fn request(&mut self, event_loop: &dyn ActiveEventLoop, request: &Request) {
        self.forget_stale_reads();
        // Pasted into the window there is: Horizon has one.
        let Some(&window_id) = self.inner.windows.keys().next() else {
            return;
        };
        match request {
            Request::SetPrimary(text) => {
                let Some(primary) = event_loop.primary_selection_ext() else {
                    return;
                };
                let data = DataTransferSendBuilder::new(text.clone())
                    .with_type(TypeHint::Plaintext, |text, _| Some(text.clone()))
                    .build();
                let _ = primary.set_primary_selection(data);
            }
            Request::PastePrimary => {
                let Some(primary) = event_loop.primary_selection_ext() else {
                    return;
                };
                if let Ok(Some(id)) = primary.primary_selection()
                    && let Ok(serial) = event_loop.fetch_data_transfer(id, &TypeHint::Plaintext)
                {
                    self.primary_reads.insert(serial, window_id);
                }
            }
            Request::Paste => self.paste(event_loop, window_id),
        }
    }

    /// Asks the clipboard for an image where the focus is in a field that
    /// takes one, and for its text otherwise: the image only where the
    /// clipboard has one, the text where it has not.
    fn paste(&mut self, event_loop: &dyn ActiveEventLoop, window_id: WindowId) {
        let field = horizon_ui::image_paste::field();
        let clipboard = event_loop.clipboard().ok().flatten();
        if let (Some(field), Some(id)) = (field, clipboard)
            && let Ok(transfer) = event_loop.data_transfer(id)
            && let Some((type_, mime_type)) = offered_image(&transfer.available_types())
            && let Ok(serial) = event_loop.fetch_data_transfer(id, type_)
        {
            let read = ImageRead {
                window_id,
                field,
                mime_type,
                asked: Instant::now(),
            };
            self.image_reads.insert(serial, read);
            return;
        }
        // (The text's paste is blitz-shell's, unchanged.)
        self.inner.handle_blitz_shell_event(
            event_loop,
            BlitzShellEvent::RequestClipboardText { window_id },
        );
    }

    /// Forgets the images asked for that were never answered: the clipboard
    /// is free not to answer one, and nothing else would let go of it.
    /// Follows the fingers' scroll on a touchpad, for it to carry on from
    /// where they lift, and stops one carrying on at whatever is done in
    /// the window next: another scroll, the pointer moved or pressed, a
    /// key, the focus gone.
    fn follow_scroll(&mut self, window_id: WindowId, event: &WindowEvent) {
        // macOS carries the scroll on itself.
        let news = scroll_news(event, cfg!(target_os = "macos"));
        if !news.stops {
            return;
        }
        let Some(view) = self.inner.windows.get_mut(&window_id) else {
            return;
        };
        let momentum = self.momentum.entry(window_id).or_default();
        if let Some(step) = momentum.stop() {
            carry_on(view, step);
        }
        let Some(fingers) = news.fingers else {
            return;
        };
        let now = Instant::now();
        if fingers.touched {
            momentum.touched();
        }
        if let Some(moved) = fingers.moved {
            momentum.moved(now, moved);
        }
        if fingers.lifted && momentum.lifted(now) {
            view.request_redraw();
        }
    }

    fn forget_stale_reads(&mut self) {
        let now = Instant::now();
        self.image_reads
            .retain(|_, read| now.duration_since(read.asked) < READ_LIMIT);
    }

    /// Draws `window_id`'s page again, and has it polled: what was handed
    /// to it is laid out.
    fn draw_again(&mut self, window_id: WindowId) {
        if let Some(view) = self.inner.windows.get_mut(&window_id) {
            view.request_redraw();
            (self.inner.proxy).send_event(BlitzShellEvent::Poll { window_id });
        }
    }

    /// The clipboard's image asked for has arrived: it is handed to the
    /// field the paste was made in, if it is still the focus and still
    /// there. False if it was not asked for here.
    fn image_arrived(&mut self, event: &WindowEvent) -> bool {
        let WindowEvent::DataTransferReceived { serial, value, .. } = event else {
            return false;
        };
        self.forget_stale_reads();
        if !self.image_reads.contains_key(serial) {
            return false;
        }
        let bytes = value.try_as_bytes();
        if (bytes.as_ref()).is_err_and(|error| error.kind() == std::io::ErrorKind::WouldBlock) {
            return true;
        }
        let Some(read) = self.image_reads.remove(serial) else {
            return true;
        };
        if let Ok(bytes) = bytes
            && horizon_ui::image_paste::paste(read.field, &read.mime_type, bytes)
        {
            self.draw_again(read.window_id);
        }
        true
    }

    /// The primary selection asked for has arrived: it is handed over as
    /// the clipboard's is, a paste. False if it was not asked for here.
    fn primary_arrived(&mut self, event: &WindowEvent) -> bool {
        let WindowEvent::DataTransferReceived { serial, value, .. } = event else {
            return false;
        };
        let Some(&window_id) = self.primary_reads.get(serial) else {
            return false;
        };
        let text = value.try_as_string();
        if (text.as_ref()).is_err_and(|error| error.kind() == std::io::ErrorKind::WouldBlock) {
            return true;
        }
        self.primary_reads.remove(serial);
        if let Ok(text) = text
            && let Some(view) = self.inner.windows.get_mut(&window_id)
        {
            view.doc
                .handle_ui_event(UiEvent::new(UiEventData::Paste(text), view.now()));
            self.draw_again(window_id);
        }
        true
    }
}

impl ApplicationHandler for Application {
    fn can_create_surfaces(&mut self, event_loop: &dyn ActiveEventLoop) {
        // Made here rather than by blitz-shell, as dioxus-native makes its
        // own: the shell the document is given is replaced before the
        // document is first laid out and can enable the input method.
        // blitz-shell resumes it below with the windows it has.
        if let Some(config) = self.pending.take() {
            let mut view = View::init(config, event_loop, &self.inner.proxy);
            let doc_id = view.doc.id();
            let shell =
                BlitzShellProvider::new(view.window.clone(), self.inner.proxy.clone(), doc_id);
            let shell = InputMethodShell {
                window: view.window.clone(),
                inner: shell,
                told: Mutex::default(),
            };
            view.doc.inner_mut().set_shell_provider(Arc::new(shell));
            self.inner.windows.insert(view.window_id(), view);
        }
        self.inner.can_create_surfaces(event_loop);
    }

    fn destroy_surfaces(&mut self, event_loop: &dyn ActiveEventLoop) {
        self.inner.destroy_surfaces(event_loop);
    }

    fn resumed(&mut self, event_loop: &dyn ActiveEventLoop) {
        self.inner.resumed(event_loop);
    }

    fn suspended(&mut self, event_loop: &dyn ActiveEventLoop) {
        self.inner.suspended(event_loop);
    }

    fn window_event(
        &mut self,
        event_loop: &dyn ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        match &event {
            WindowEvent::RedrawRequested => {
                if let Some(view) = self.inner.windows.get_mut(&window_id) {
                    let started = Instant::now();
                    let rate = refresh_millihertz(view);
                    let refresh = every_nth_refresh(rate, 1);
                    let momentum = self.momentum.entry(window_id).or_default();
                    if let Some(step) = momentum.advance(started, refresh) {
                        carry_on(view, step);
                    }
                    let animation = redraw(view).then(|| animation_interval(rate));
                    // A scroll carrying on moves at every refresh.
                    let glide = momentum.gliding().then_some(refresh);
                    match animation.into_iter().chain(glide).min() {
                        Some(interval) => {
                            self.animation_frames.insert(window_id, started + interval)
                        }
                        None => self.animation_frames.remove(&window_id),
                    };
                }
                (self.inner.proxy).send_event(BlitzShellEvent::Poll { window_id });
                return;
            }
            // Passed on too: blitz-shell's accessibility follows it.
            WindowEvent::Focused(focused) => crate::window::set_active(*focused),
            event if self.image_arrived(event) => return,
            event if self.primary_arrived(event) => return,
            event => self.follow_scroll(window_id, event),
        }
        self.inner.window_event(event_loop, window_id, event);
    }

    /// The windows whose animation's next frame is due are drawn; the event
    /// loop sleeps until the next that is not.
    fn about_to_wait(&mut self, event_loop: &dyn ActiveEventLoop) {
        self.inner.about_to_wait(event_loop);
        let now = Instant::now();
        let due: Vec<WindowId> = (self.animation_frames.iter())
            .filter(|(_, at)| **at <= now)
            .map(|(window, _)| *window)
            .collect();
        for window_id in due {
            self.animation_frames.remove(&window_id);
            if let Some(view) = self.inner.windows.get(&window_id) {
                view.request_redraw();
            }
        }
        let mut next = self.animation_frames.values().copied().min();
        for view in self.inner.windows.values() {
            if let Some(at) = view.doc.inner().needs_wakeup_at() {
                let remaining = at - view.now();
                if remaining.is_zero() {
                    view.request_redraw();
                } else {
                    let deadline = now + remaining;
                    next = Some(next.map_or(deadline, |next| next.min(deadline)));
                }
            }
        }
        event_loop.set_control_flow(next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }

    fn proxy_wake_up(&mut self, event_loop: &dyn ActiveEventLoop) {
        while let Ok(event) = self.inner.event_queue.try_recv() {
            match event {
                BlitzShellEvent::Embedder(event) => {
                    let event: &dyn Any = &*event;
                    if let Some(request) = event.downcast_ref::<Request>() {
                        self.request(event_loop, request);
                    }
                }
                // The first frame is painted here too, laid out as every
                // other is.
                BlitzShellEvent::ResumeReady { window_id } => {
                    if let Some(view) = self.inner.windows.get_mut(&window_id) {
                        complete_resume(view);
                    }
                    (self.inner.proxy).send_event(BlitzShellEvent::Poll { window_id });
                }
                event => self.inner.handle_blitz_shell_event(event_loop, event),
            }
        }
    }

    /// blitz-shell's: macOS's standard key bindings (`deleteBackward:`,
    /// the only way Backspace reaches a text input there) go to its windows.
    #[cfg(target_os = "macos")]
    fn macos_handler(
        &mut self,
    ) -> Option<&mut dyn winit::platform::macos::ApplicationHandlerExtMacOS> {
        self.inner.macos_handler()
    }
}

/// Finishes the window's renderer, once it is ready, and paints the first
/// frame.
///
/// A copy of blitz-shell's `View::complete_resume` at the version
/// `Cargo.toml` pins, with `horizon_ui::frame` where that resolves and
/// settles the document, as [`redraw`] has it: compare it with the new
/// version's when Blitz is moved. The waker it gives the window is blitz-shell's
/// `create_waker`'s, which blitz-shell does not export. False if the
/// renderer is not ready yet.
fn complete_resume(view: &mut View<Renderer>) -> bool {
    if !view.renderer.complete_resume() {
        return false;
    }
    let window_id = view.window_id();

    // Resync the renderer to the current viewport: resizes that arrived
    // while the renderer was pending did not reach it.
    let animation_time = view.now();
    horizon_ui::frame(animation_time);
    let mut inner = view.doc.inner_mut();
    let (width, height) = inner.viewport().window_size;
    let scale = inner.viewport().scale_f64();
    let insets = view.safe_area_insets;

    inner.can_create_surfaces(&mut view.renderer as _);

    // The render surface covers the entire window, including the safe area
    view.renderer.set_size(
        width + insets.left + insets.right,
        height + insets.top + insets.bottom,
    );

    view.renderer.render(|scene| {
        paint_scene(
            scene,
            &mut inner,
            scale,
            width,
            height,
            insets.left,
            insets.top,
        )
    });
    drop(inner);

    view.waker = Some(Waker::from(Arc::new(PollOnWake {
        proxy: view.proxy.clone(),
        window_id,
    })));
    true
}

/// Wakes the window's document to be polled.
struct PollOnWake {
    proxy: BlitzShellProxy,
    window_id: WindowId,
}

impl Wake for PollOnWake {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        let window_id = self.window_id;
        self.proxy.send_event(BlitzShellEvent::Poll { window_id });
    }
}

/// Lays the document out with `horizon-ui` and paints it. Whether the page
/// is animating, visible and not waiting on a resource: the frame its
/// animation draws next is the caller's to ask for.
///
/// A copy of blitz-shell's `View::redraw` at the version `Cargo.toml`
/// pins, with `horizon_ui::frame` where that resolves and settles the
/// document (`horizon_ui::frame` dispatches what laying out queued, and
/// lays out again, itself), and with the next frame for an animation
/// returned rather than asked for at once: when Blitz is moved to another
/// version, compare this with that version's `View::redraw` and carry its
/// changes over.
fn redraw(view: &mut View<Renderer>) -> bool {
    // A renderer that is polled rather than ready by `ResumeReady` is
    // finished here.
    if view.renderer.is_pending() {
        if !complete_resume(view) {
            view.window.request_redraw();
        }
        return false;
    }

    let animation_time = view.now();
    horizon_ui::frame(animation_time);

    let is_visible = view.is_visible;
    let mut inner = view.doc.inner_mut();

    // Unregister resources (e.g. textures) from dropped custom widget nodes
    for id in inner.take_pending_resource_deallocations() {
        view.renderer.unregister_resource(id);
    }

    let (width, height) = inner.viewport().window_size;
    let scale = inner.viewport().scale_f64();
    let is_animating = inner.is_animating();
    let is_blocked = inner.has_pending_critical_resources();
    let insets = view.safe_area_insets;

    // The accessibility tree follows the document as laid out.
    if !is_blocked && inner.has_changes() {
        view.accessibility.update_tree(&inner);
        inner.clear_changes();
    }

    if !is_blocked && is_visible {
        view.renderer.render(|scene| {
            paint_scene(
                scene,
                &mut inner,
                scale,
                width,
                height,
                insets.left,
                insets.top,
            )
        });
    }

    drop(inner);

    !is_blocked && is_visible && is_animating
}

/// What a window event is to the touchpad scroll in the window.
#[derive(Debug, PartialEq)]
struct ScrollNews {
    /// A scroll carrying on stops: something else is done in the window.
    stops: bool,
    /// The fingers on the touchpad, where the window is to carry their
    /// scroll on.
    fingers: Option<Fingers>,
}

/// The fingers' scroll on a touchpad, as an event tells of it.
#[derive(Debug, PartialEq)]
struct Fingers {
    /// They touched down, or their scroll was cancelled: what they moved
    /// before is another scroll's.
    touched: bool,
    /// How far they moved the scroll, in pixels. Not where they moved it
    /// by nothing: the event that tells of the lift moves nothing, and is
    /// not the fingers still moving.
    moved: Option<(f64, f64)>,
    lifted: bool,
}

/// What `event` is to the window's touchpad scroll, on a system that
/// carries a scroll on after the lift itself, or (`system_carries_on`
/// false) leaves it to the window. Another scroll, the pointer moved or
/// pressed, a key pressed or the focus gone stop a scroll carrying on.
fn scroll_news(event: &WindowEvent, system_carries_on: bool) -> ScrollNews {
    let stops = match event {
        WindowEvent::MouseWheel { .. }
        | WindowEvent::PointerMoved { .. }
        | WindowEvent::PointerLeft { .. }
        | WindowEvent::Focused(false) => true,
        WindowEvent::PointerButton { state, .. } => state.is_pressed(),
        WindowEvent::KeyboardInput { event, .. } => event.state.is_pressed(),
        _ => false,
    };
    let fingers = match event {
        WindowEvent::MouseWheel {
            delta,
            phase,
            source: ScrollSource::Finger,
            ..
        } if !system_carries_on => Some(Fingers {
            touched: matches!(phase, TouchPhase::Started | TouchPhase::Cancelled),
            moved: match delta {
                MouseScrollDelta::PixelDelta(moved) if moved.x != 0. || moved.y != 0. => {
                    Some((moved.x, moved.y))
                }
                _ => None,
            },
            lifted: *phase == TouchPhase::Ended,
        }),
        _ => None,
    };
    ScrollNews { stops, fingers }
}

/// Sends the window's document a part of a scroll carrying on, as the
/// wheel event of a system that carries a scroll on: at the pointer, like
/// the fingers' own.
///
/// The event is made as blitz-shell makes the window's own wheel events
/// (`View::handle_winit_event`, `WindowEvent::MouseWheel`, at the version
/// `Cargo.toml` pins), the modifiers turned as its private
/// `winit_modifiers_to_kbt_modifiers` turns them: compare it with the new
/// version's when Blitz is moved.
fn carry_on(view: &mut View<Renderer>, step: Step) {
    let held = view.keyboard_modifiers.state();
    let mut mods = Modifiers::default();
    mods.set(Modifiers::CONTROL, held.control_key());
    mods.set(Modifiers::ALT, held.alt_key());
    mods.set(Modifiers::SHIFT, held.shift_key());
    mods.set(Modifiers::META, held.meta_key());
    let wheel = BlitzWheelEvent {
        delta: BlitzWheelDelta::Pixels(step.delta.0, step.delta.1),
        phase: step.phase,
        source: BlitzWheelSource::Momentum,
        coords: view.pointer_coords(view.pointer_pos),
        buttons: view.buttons,
        mods,
        element: Default::default(),
    };
    view.doc
        .handle_ui_event(UiEvent::new(UiEventData::Wheel(wheel), view.now()));
}

/// The display's refresh rate under the window, in millihertz, if the
/// desktop says.
fn refresh_millihertz(view: &View<Renderer>) -> Option<u32> {
    let mode = view.window.current_monitor()?.current_video_mode()?;
    Some(mode.refresh_rate_millihertz()?.get())
}

/// How long after a frame the next one an animation alone asks for is
/// drawn: [`crate::window::animation_every_nth_refresh`] refreshes of a
/// display refreshing at `millihertz` (60 Hz where that is not known).
fn animation_interval(millihertz: Option<u32>) -> Duration {
    every_nth_refresh(millihertz, crate::window::animation_every_nth_refresh())
}

fn every_nth_refresh(millihertz: Option<u32>, every: u32) -> Duration {
    let millihertz = millihertz.filter(|rate| *rate > 0).unwrap_or(60_000);
    Duration::from_secs_f64(f64::from(every.max(1)) * 1000. / f64::from(millihertz))
}

/// The image to ask the clipboard for among the `types` it offers, with
/// the MIME type it is. None where it offers no image.
fn offered_image<'a>(types: &[&'a dyn TransferType]) -> Option<(&'a dyn TransferType, String)> {
    let mut named: Vec<_> = types.iter().map(|type_| image_type(*type_)).collect();
    let asked = asked_image(&named)?;
    Some((types[asked], named.swap_remove(asked)?))
}

/// Which of the types a clipboard offers is asked for as its image, each
/// given as the image `named` says it is: one of the [`PREFERRED`] where
/// there is one, the first image otherwise.
fn asked_image(named: &[Option<String>]) -> Option<usize> {
    let at = |wanted: &str| {
        named
            .iter()
            .position(|named| named.as_deref() == Some(wanted))
    };
    (PREFERRED.iter().find_map(|preferred| at(preferred)))
        .or_else(|| named.iter().position(Option::is_some))
}

/// The MIME type of the image `type_` is, as the clipboard names it: none
/// for what is not an image, and for one whose format is not told.
fn image_type(type_: &dyn TransferType) -> Option<String> {
    // Wayland names every type it offers; a hint names only the formats
    // winit knows.
    #[cfg(target_os = "linux")]
    if let Some(named) = type_.cast_ref::<winit::platform::wayland::MimeType>() {
        let named = named.to_string();
        return named.starts_with("image/").then_some(named);
    }
    let TypeHint::Image {
        extension_hint: Some(extension),
    } = type_.hint()?
    else {
        return None;
    };
    let named = match extension {
        "bmp" => "image/bmp",
        "gif" => "image/gif",
        "jpg" => "image/jpeg",
        "png" => "image/png",
        "raw" => "image/x-raw",
        "svg" => "image/svg+xml",
        "tiff" => "image/tiff",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        _ => return None,
    };
    Some(named.to_string())
}

/// blitz-shell's shell for a window, but for the input method: enabled
/// with its cursor area declared as a capability, with a first value.
/// Without the capability winit discards every later cursor area, and the
/// input method's candidates are placed without regard to the caret.
/// Upstream's own fix for this is DioxusLabs/blitz#844.
///
/// The kind of text ([`horizon_ui::input_purpose`]) is declared and told
/// the same way, with every cursor area. Over Wayland, winit sends the
/// compositor a kind only when it is declared; GNOME's input method
/// otherwise goes on with the kind the last window that sent one gave it,
/// and a password field's takes its IBus input sources away from the
/// switcher while this window has the focus.
///
/// A cursor area and kind the input method was last told are not told it
/// again ([`Told`]): the document tells them after every layout, and
/// neither mutter nor GNOME Shell drops a repeat, so each would reach
/// GNOME Shell's script and IBus once a frame.
struct InputMethodShell {
    window: Arc<dyn winit::window::Window>,
    inner: BlitzShellProvider,
    told: Mutex<Told>,
}

/// Where the text is and its kind, as the input method was last told
/// them since it was last turned on or off.
#[derive(Default)]
struct Told(Option<((f32, f32, f32, f32), ImePurpose)>);

impl Told {
    /// Whether `now` is news to the input method, kept as what it was told
    /// if so.
    fn news(&mut self, now: ((f32, f32, f32, f32), ImePurpose)) -> bool {
        let news = self.0 != Some(now);
        self.0 = Some(now);
        news
    }

    /// Turning the input method on tells it an area of its own, and off
    /// lets go of what it was told.
    fn forget(&mut self) {
        self.0 = None;
    }
}

/// The kind of text what has the focus takes, in winit's words.
fn purpose() -> ImePurpose {
    match horizon_ui::input_purpose() {
        horizon_ui::InputPurpose::Normal => ImePurpose::Normal,
        horizon_ui::InputPurpose::Terminal => ImePurpose::Terminal,
    }
}

impl ShellProvider for InputMethodShell {
    fn set_ime_enabled(&self, is_enabled: bool) {
        self.told.lock().unwrap().forget();
        if !is_enabled {
            return self.inner.set_ime_enabled(false);
        }
        let capabilities = ImeCapabilities::new()
            .with_cursor_area()
            .with_hint_and_purpose();
        let data = ImeRequestData::default()
            .with_cursor_area(
                LogicalPosition::new(0.0, 0.0).into(),
                LogicalSize::new(1.0, 1.0).into(),
            )
            .with_hint_and_purpose(ImeHint::NONE, purpose());
        if let Some(request) = ImeEnableRequest::new(capabilities, data) {
            let _ = self.window.request_ime_update(ImeRequest::Enable(request));
        }
    }

    fn set_ime_cursor_area(&self, x: f32, y: f32, width: f32, height: f32) {
        let purpose = purpose();
        if !(self.told.lock().unwrap()).news(((x, y, width, height), purpose)) {
            return;
        }
        let data = ImeRequestData::default()
            .with_cursor_area(
                LogicalPosition::new(x, y).into(),
                LogicalSize::new(width, height).into(),
            )
            .with_hint_and_purpose(ImeHint::NONE, purpose);
        let _ = self.window.request_ime_update(ImeRequest::Update(data));
    }

    // The rest is blitz-shell's.
    fn request_redraw(&self) {
        self.inner.request_redraw();
    }
    fn set_cursor(&self, icon: Option<CursorIcon>) {
        self.inner.set_cursor(icon);
    }
    fn set_window_title(&self, title: String) {
        self.inner.set_window_title(title);
    }
    fn request_clipboard_text(&self) -> Result<(), ClipboardError> {
        // The window asks the clipboard: an image at a field that takes
        // one, and the text otherwise ([`Request::Paste`]).
        send(Request::Paste);
        Ok(())
    }
    fn set_clipboard_text(&self, text: String) -> Result<(), ClipboardError> {
        self.inner.set_clipboard_text(text)
    }
    fn open_file_dialog(
        &self,
        multiple: bool,
        filter: Option<FileDialogFilter>,
    ) -> Vec<std::path::PathBuf> {
        self.inner.open_file_dialog(multiple, filter)
    }
    fn request_window_close(&self) {
        self.inner.request_window_close();
    }
    fn set_window_minimized(&self, minimized: bool) {
        self.inner.set_window_minimized(minimized);
    }
    fn set_window_maximized(&self, maximized: bool) {
        self.inner.set_window_maximized(maximized);
    }
    fn is_window_maximized(&self) -> bool {
        self.inner.is_window_maximized()
    }
    fn set_window_decorations(&self, decorations: bool) {
        self.inner.set_window_decorations(decorations);
    }
    fn drag_window(&self) {
        self.inner.drag_window();
    }
}

#[cfg(test)]
mod tests {
    use winit::window::ImePurpose;

    use super::Told;

    /// What stops a scroll carrying on, and what of the fingers' scroll
    /// the window follows. (A key, which stops it too, is not made here:
    /// winit's key event cannot be made outside it.)
    #[test]
    fn a_scroll_carries_on_from_the_fingers_alone_until_something_else_is_done() {
        use winit::dpi::PhysicalPosition;
        use winit::event::{
            ButtonSource, ElementState, MouseButton, MouseScrollDelta, PointerKind, PointerSource,
            ScrollSource, TouchPhase, WindowEvent,
        };

        use super::{Fingers, ScrollNews, scroll_news};

        let wheel = |delta, phase, source| WindowEvent::MouseWheel {
            device_id: None,
            delta,
            phase,
            source,
        };
        let pixels = |x, y| MouseScrollDelta::PixelDelta(PhysicalPosition::new(x, y));
        let fingers = |touched, moved, lifted| ScrollNews {
            stops: true,
            fingers: Some(Fingers {
                touched,
                moved,
                lifted,
            }),
        };
        let stops = ScrollNews {
            stops: true,
            fingers: None,
        };
        let nothing = ScrollNews {
            stops: false,
            fingers: None,
        };
        let news = |event: &WindowEvent| scroll_news(event, false);

        // The fingers touch down, move the scroll and lift: each of their
        // events stops what carries on of a scroll before.
        let (started, moved, ended) = (TouchPhase::Started, TouchPhase::Moved, TouchPhase::Ended);
        let finger = ScrollSource::Finger;
        let touch = wheel(pixels(0., 12.), started, finger);
        assert_eq!(news(&touch), fingers(true, Some((0., 12.)), false));
        let slide = wheel(pixels(-3., 0.), moved, finger);
        assert_eq!(news(&slide), fingers(false, Some((-3., 0.)), false));
        let lift = wheel(pixels(0., 0.), ended, finger);
        assert_eq!(news(&lift), fingers(false, None, true));
        let cancel = wheel(pixels(0., 0.), TouchPhase::Cancelled, finger);
        assert_eq!(news(&cancel), fingers(true, None, false));
        // A scroll by lines is not one the window follows.
        let lines = wheel(MouseScrollDelta::LineDelta(0., 1.), moved, finger);
        assert_eq!(news(&lines), fingers(false, None, false));

        // A mouse's wheel, and a scroll the system carries on itself.
        let mouse = wheel(
            MouseScrollDelta::LineDelta(0., 1.),
            moved,
            ScrollSource::Wheel,
        );
        assert_eq!(news(&mouse), stops);
        let system = wheel(pixels(0., 4.), moved, ScrollSource::Momentum);
        assert_eq!(news(&system), stops);
        // Where the system carries the fingers' scroll on, the window
        // does not.
        assert_eq!(scroll_news(&touch, true), stops);

        // The pointer moved, pressed or gone, and the focus gone.
        let at = PhysicalPosition::new(10., 10.);
        let pointer_moved = WindowEvent::PointerMoved {
            device_id: None,
            position: at,
            primary: true,
            source: PointerSource::Mouse,
        };
        assert_eq!(news(&pointer_moved), stops);
        let left = WindowEvent::PointerLeft {
            device_id: None,
            position: None,
            primary: true,
            kind: PointerKind::Mouse,
        };
        assert_eq!(news(&left), stops);
        let button = |state| WindowEvent::PointerButton {
            device_id: None,
            state,
            position: at,
            primary: true,
            button: ButtonSource::Mouse(MouseButton::Left),
            is_macos_activation_click: false,
        };
        assert_eq!(news(&button(ElementState::Pressed)), stops);
        assert_eq!(news(&button(ElementState::Released)), nothing);
        assert_eq!(news(&WindowEvent::Focused(false)), stops);
        assert_eq!(news(&WindowEvent::Focused(true)), nothing);
        assert_eq!(news(&WindowEvent::RedrawRequested), nothing);
    }

    #[test]
    fn the_input_method_is_told_what_changed_and_again_once_turned_on() {
        let caret = (10., 20., 8., 16.);
        let mut told = Told::default();
        assert!(told.news((caret, ImePurpose::Terminal)));
        // The next frame's layout, with nothing moved.
        assert!(!told.news((caret, ImePurpose::Terminal)));
        // The caret moved, then the focus went to a text field there.
        assert!(told.news(((18., 20., 8., 16.), ImePurpose::Terminal)));
        assert!(told.news(((18., 20., 8., 16.), ImePurpose::Normal)));
        // Turned on again, the input method has an area of its own.
        told.forget();
        assert!(told.news(((18., 20., 8., 16.), ImePurpose::Normal)));
    }

    /// Of the images a clipboard offers, the one asked for is one a view
    /// draws where there is one, and the first otherwise: never one taken
    /// for another format.
    #[test]
    fn the_image_asked_of_the_clipboard_is_one_drawn_where_it_offers_one() {
        use super::{asked_image, image_type, offered_image};

        use winit::data_transfer::{TransferType, TypeHint};

        let asked = |offered: &[&'static str]| {
            let named: Vec<_> = (offered.iter())
                .map(|named| named.starts_with("image/").then(|| named.to_string()))
                .collect();
            asked_image(&named).map(|at| offered[at])
        };
        // What a browser offers a copied image as: PNG after other
        // formats.
        let offered = ["audio/x-riff", "image/webp", "image/jxl", "image/png"];
        assert_eq!(asked(&offered), Some("image/png"));
        assert_eq!(asked(&offered[..3]), Some("image/webp"));
        assert_eq!(
            asked(&["text/html", "image/jxl", "image/tiff"]),
            Some("image/jxl")
        );
        assert_eq!(asked(&offered[..1]), None);

        // A type tells its format by its name, or by a hint that names
        // one.
        let image = |extension| TypeHint::Image {
            extension_hint: Some(extension),
        };
        let unnamed = TypeHint::Image {
            extension_hint: None,
        };
        assert_eq!(image_type(&image("jpg")).as_deref(), Some("image/jpeg"));
        assert_eq!(image_type(&unnamed), None);
        assert_eq!(image_type(&TypeHint::Plaintext), None);
        let types: [&dyn TransferType; 3] = [&TypeHint::Plaintext, &image("tiff"), &image("png")];
        let (type_, named) = offered_image(&types).expect("an image");
        assert_eq!(
            (type_.hint(), named.as_str()),
            (Some(image("png")), "image/png")
        );
    }

    #[test]
    fn an_animation_is_drawn_on_every_nth_refresh_of_the_display() {
        use std::time::Duration;

        use super::every_nth_refresh;

        let close = |interval: Duration, milliseconds: f64| {
            (interval.as_secs_f64() * 1000. - milliseconds).abs() < 1e-6
        };
        // Every third refresh of a 60 Hz display: 20 frames a second.
        assert!(close(every_nth_refresh(Some(60_000), 3), 50.));
        // Of a 120 Hz one: 40.
        assert!(close(every_nth_refresh(Some(120_000), 3), 25.));
        // A display that does not say is taken to refresh at 60 Hz.
        assert!(close(every_nth_refresh(None, 3), 50.));
        assert!(close(every_nth_refresh(Some(0), 3), 50.));
        // Every refresh is the least.
        assert!(close(every_nth_refresh(Some(60_000), 0), 1000. / 60.));
    }
}

//! `TerminalCore`: one terminal, over libghostty-vt. The daemon has one
//! for each session, and a view has one for each session it shows
//! (`docs/terminal-stream-design.md`). Behind it are the engine's
//! terminal, its callbacks, and a render state the rows are read through.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use libghostty_vt::Terminal;
use libghostty_vt::color as engine_color;
use libghostty_vt::effect;
use libghostty_vt::fmt::{Format, Formatter};
use libghostty_vt::grid_ref::TrackedGridRef;
use libghostty_vt::mode::Mode;
use libghostty_vt::point::{Coordinate, Point};
use libghostty_vt::report::SizeReportSize;
use libghostty_vt::selection::Selection;
use libghostty_vt::snapshot::Decoder;
use libghostty_vt::terminal::ScrollViewport;
use termwiz::input::{KeyCode, Modifiers};

#[cfg(test)]
pub(crate) use self::color::Rgb;
pub use self::color::TerminalColorScheme;
use self::events::EventSink;
pub(crate) use self::events::TerminalEvents;
use self::input::{arrow_scroll_input, sgr_mouse_input, sgr_mouse_wheel_input};
pub use self::keys::KeyStroke;
use self::osc_notify::OscNotificationScanner;
use self::render::{Engine, alternate_screen, mode, mouse_mode};
use crate::types::{
    KeyEventKind, TerminalFrame, TerminalMouseKind, TerminalMouseReport, TerminalScroll,
    TerminalSelectionKind, TerminalSelectionPoint, TerminalSize,
};

mod color;
#[cfg(test)]
mod engine_observations;
mod events;
mod input;
mod keys;
mod osc_notify;
mod program_status;
mod render;

/// Built-in fallback for the scrollback's depth, used by
/// [`TerminalCore::new`]: a real session goes through
/// [`TerminalCore::with_scrollback`], fed from the host's configuration.
pub const DEFAULT_SCROLLBACK_LINES: usize = 10_000;

/// How long a synchronized update (mode 2026) may hold the screen before it
/// is let go without the program's say: the engine has no clock of its own.
/// alacritty_terminal's own value, kept.
const SYNC_UPDATE_TIMEOUT: Duration = Duration::from_millis(150);

pub struct TerminalCore {
    terminal: Engine,
    /// For the cursor's shape, which the engine keeps nowhere else.
    render: Rc<RefCell<render::Draw>>,
    /// The frame as it was when a synchronized update's hold began, while
    /// one is held: the engine writes to its screen through a hold, and
    /// what is shown meanwhile is what was there before it.
    held_frame: Rc<RefCell<Option<TerminalFrame>>>,
    /// Which characters a row's builder marks as drawn as shapes rather
    /// than from a font: the view's to say (none, by default).
    shaped: Rc<Cell<render::Shaped>>,
    events: EventSink,
    /// Strips desktop-notification and program-status OSC sequences off the
    /// PTY stream ahead of the engine (`core::osc_notify`).
    osc_notifications: OscNotificationScanner,
    size: Rc<Cell<TerminalSize>>,
    /// When the hold of a synchronized update began, while one is held, and
    /// whether one was let go since it was last asked.
    held_since: Rc<Cell<Option<Instant>>>,
    /// Where a selection began, kept on the text it began on, and its kind.
    anchor: Option<(TrackedGridRef<'static>, TerminalSelectionKind)>,
}

struct TerminalEffects {
    events: EventSink,
    size: Rc<Cell<TerminalSize>>,
    render: Rc<RefCell<render::Draw>>,
    held_frame: Rc<RefCell<Option<TerminalFrame>>>,
    held_since: Rc<Cell<Option<Instant>>>,
    shaped: Rc<Cell<render::Shaped>>,
}

impl effect::OnPtyWrite for TerminalEffects {
    fn on_pty_write(&mut self, _: &Terminal<'_>, data: &[u8]) {
        self.events.pty_write(data);
    }
}
impl effect::OnBell for TerminalEffects {
    fn on_bell(&mut self, _: &Terminal<'_>) {
        self.events.bell();
    }
}
impl effect::OnTitleChanged for TerminalEffects {
    fn on_title_changed(&mut self, terminal: &Terminal<'_>) {
        self.events.title(terminal.title().unwrap_or_default());
    }
}
impl effect::OnClipboardWrite for TerminalEffects {
    fn on_clipboard_write<'t>(
        &mut self,
        _: &'t Terminal<'_>,
        write: effect::ClipboardWrite<'t>,
    ) -> effect::Replied {
        let result = match write.contents().next() {
            Some(content) if self.events.clipboard_write(content.data) => Ok(()),
            _ => Err(effect::ClipboardWriteError::InvalidData),
        };
        write.reply(result).finish()
    }
}
impl effect::OnSize for TerminalEffects {
    fn on_size(&mut self, _: &Terminal<'_>) -> Option<SizeReportSize> {
        let size = self.size.get();
        let (cell_width, cell_height) = cell_pixels(size);
        Some(SizeReportSize {
            rows: size.rows,
            columns: size.cols,
            cell_width,
            cell_height,
        })
    }
}
impl effect::OnRenderHold for TerminalEffects {
    fn on_render_hold(&mut self, terminal: &Terminal<'_>, holding: bool) {
        if holding {
            self.held_since.set(Some(Instant::now()));
            *self.held_frame.borrow_mut() = Some(render::snapshot_frame(
                terminal,
                &self.render,
                self.size.get(),
                self.shaped.get(),
            ));
        } else {
            self.held_since.set(None);
            self.held_frame.borrow_mut().take();
        }
    }
}

impl TerminalCore {
    pub fn new(size: TerminalSize) -> Self {
        Self::with_scrollback(size, DEFAULT_SCROLLBACK_LINES)
    }

    pub fn with_scrollback(size: TerminalSize, scrollback_lines: usize) -> Self {
        let size = size.normalized();
        let mut terminal = Terminal::new(size.cols, size.rows).expect("a terminal");
        // The engine bounds its history in bytes by default, to about a
        // page: the bound here is the lines asked for.
        let _ = terminal.set_scrollback_max_bytes(Some(usize::MAX));
        let _ = terminal.set_scrollback_max_lines(Some(scrollback_lines));
        let (cell_width, cell_height) = cell_pixels(size);
        let _ = terminal.resize(size.cols, size.rows, cell_width, cell_height);
        Self::around(terminal, size)
    }

    /// A terminal from a state another wrote out
    /// ([`Self::state`]): a view's own, which takes in the bytes that
    /// follow that state.
    pub fn from_state(state: &[u8]) -> Option<Self> {
        let mut decoder = Decoder::new_buf(state).ok()?;
        let _ = decoder.set_retain_continuation(true);
        // The screen is read first and is a terminal already; the rest
        // (the history) is read after it.
        let mut ready = decoder.ready().ok()?;
        while let Ok(Some(_)) = ready.next() {}
        let terminal = ready.into_terminal();
        let size = TerminalSize::new(terminal.cols().ok()?, terminal.rows().ok()?);
        Some(Self::around(terminal, size))
    }

    /// The bytes taken in that the engine has not had yet: the start of a
    /// sequence the core holds back until it sees whether it is one of its
    /// own. A core made from [`Self::state`] takes these in first.
    pub fn unread(&self) -> Vec<u8> {
        self.osc_notifications.unread()
    }

    /// How many lines of history the terminal keeps.
    pub fn set_scrollback_lines(&mut self, lines: usize) {
        let _ = self.terminal.set_scrollback_max_bytes(Some(usize::MAX));
        let _ = self.terminal.set_scrollback_max_lines(Some(lines));
    }

    pub fn size(&self) -> TerminalSize {
        self.size.get()
    }

    /// The terminal's whole state, for [`Self::from_state`].
    pub fn state(&mut self) -> Vec<u8> {
        let mut state = Vec::new();
        let _ = self.terminal.encode_snapshot(&mut state);
        state
    }

    /// The state as far as the screen and the history nearest
    /// it (the engine writes the screen first): what a view that fell
    /// behind is sent, small enough to read at once.
    pub fn state_of_the_screen(&mut self) -> Vec<u8> {
        let mut state = self.state();
        let screen = Decoder::new_buf(&state)
            .and_then(Decoder::ready)
            .and_then(|ready| ready.decoder().source_offset());
        if let Ok(screen) = screen {
            state.truncate(screen);
        }
        state
    }

    /// The engine's terminal with its callbacks and what the core keeps
    /// beside it.
    fn around(mut terminal: Engine, size: TerminalSize) -> Self {
        // So that the state can be written out with an escape sequence or
        // a character half read.
        let _ = terminal.set_continuation_max_bytes(4096);

        let events = EventSink::default();
        let size = Rc::new(Cell::new(size));
        let held_since = Rc::new(Cell::new(None));

        let render = Rc::new(RefCell::new(render::Draw::new()));
        let held_frame = Rc::new(RefCell::new(None));
        let shaped: Rc<Cell<render::Shaped>> = Rc::new(Cell::new(|_| false));
        let handler = TerminalEffects {
            events: events.clone(),
            size: size.clone(),
            render: render.clone(),
            held_frame: held_frame.clone(),
            held_since: held_since.clone(),
            shaped: shaped.clone(),
        };
        terminal
            .register_effects(handler)
            .and_then(|effects| effects.with_on_pty_write())
            .and_then(|effects| effects.with_on_bell())
            .and_then(|effects| effects.with_on_title_changed())
            .and_then(|effects| effects.with_on_clipboard_write())
            .and_then(|effects| effects.with_on_size())
            .and_then(|effects| effects.with_on_render_hold())
            .expect("register terminal effects");

        let mut core = Self {
            terminal,
            render,
            held_frame,
            shaped,
            events,
            osc_notifications: OscNotificationScanner::default(),
            size,
            held_since,
            anchor: None,
        };
        core.set_color_scheme(TerminalColorScheme::default());
        core
    }

    /// The host's colors: what the engine answers a program that asks
    /// (OSC 4/10/11/12) with, where the program has set none of its own.
    pub fn set_color_scheme(&mut self, scheme: TerminalColorScheme) {
        self.render.borrow_mut().written();
        let rgb = |color: color::Rgb| engine_color::Rgb {
            r: color.r,
            g: color.g,
            b: color.b,
        };
        let _ = (self.terminal).set_default_fg_color(Some(rgb(scheme.foreground)));
        let _ = (self.terminal).set_default_bg_color(Some(rgb(scheme.background)));
        let _ = (self.terminal).set_default_cursor_color(Some(rgb(scheme.cursor)));
        if let Ok(mut palette) = self.terminal.default_color_palette() {
            for (index, color) in scheme.ansi().into_iter().enumerate() {
                palette.0[index] = rgb(color);
            }
            let _ = self.terminal.set_default_color_palette(Some(palette));
        }
    }

    /// Takes in bytes the daemon's terminal took in: what a
    /// view's terminal does with them. What the engine would answer, ring
    /// or copy is the daemon's to do, once, and is let go of here.
    pub fn take_in(&mut self, bytes: &[u8]) {
        let _ = self.write_vt(bytes);
    }

    /// Lets a synchronized update's hold go where the daemon's
    /// clock let its terminal's go (`TerminalUpdate::HoldReleased`).
    pub fn release_hold(&mut self) {
        let _ = self.flush_sync_update();
    }

    pub(crate) fn write_vt(&mut self, bytes: &[u8]) -> TerminalEvents {
        self.render.borrow_mut().written();
        let scanned = self.osc_notifications.feed(bytes);
        let bytes = scanned.bytes;
        // A program tells whether OSC 7501 is read by which answer comes
        // first, this one or the engine's to a question sent right after
        // it (Claude Code sends DA1): the engine takes in the bytes up to
        // each question before it is answered.
        let mut fed = 0;
        let mut program_status = Vec::new();
        for (at, message) in scanned.program_status {
            match message {
                program_status::Message::Query => {
                    self.terminal.vt_write(&bytes[fed..at]);
                    fed = at;
                    self.events.pty_write(program_status::QUERY_REPLY);
                }
                program_status::Message::Update(update) => program_status.push(update),
            }
        }
        self.terminal.vt_write(&bytes[fed..]);
        // (Again: a synchronized update's hold reads a frame partway through
        // the bytes, and what followed it changed the rows again.)
        self.render.borrow_mut().written();

        let mut events = self.events.drain();
        events.output = bytes;
        events.notifications = scanned.notifications;
        events.program_status = program_status;
        events
    }

    /// When a synchronized update's hold is let go without the program's
    /// say, while one is held.
    pub fn sync_flush_deadline(&self) -> Option<Instant> {
        self.held_since
            .get()
            .map(|since| since + SYNC_UPDATE_TIMEOUT)
    }

    /// Lets a synchronized update's hold go.
    pub(crate) fn flush_sync_update(&mut self) -> TerminalEvents {
        let _ = self.terminal.set_mode(Mode::SYNC_OUTPUT, false);
        self.held_since.set(None);
        self.held_frame.borrow_mut().take();
        self.events.drain()
    }

    pub fn resize(&mut self, size: TerminalSize) {
        self.render.borrow_mut().written();
        let size = size.normalized();
        self.size.set(size);
        let (cell_width, cell_height) = cell_pixels(size);
        let _ = (self.terminal).resize(size.cols, size.rows, cell_width, cell_height);
    }

    pub fn scroll_display(&mut self, lines: i32) {
        // (The engine counts down the screen: back into history is up.)
        let _ = self
            .terminal
            .scroll_viewport(ScrollViewport::Delta(-(lines as isize)));
    }

    /// Puts the viewport `rows` rows above the live bottom, or as far as
    /// the history goes, and says how far that is
    /// (`docs/terminal-scrollback-design.md` §3.1).
    pub fn scroll_back_to(&mut self, rows: usize) -> usize {
        let history = self.terminal.scrollback_rows().unwrap_or(0);
        let wanted = rows.min(history);
        let now = render::display_offset(&self.terminal).min(history);
        if wanted == 0 {
            let _ = self.terminal.scroll_viewport(ScrollViewport::Bottom);
        } else if wanted != now {
            let moved = now as isize - wanted as isize;
            let _ = self.terminal.scroll_viewport(ScrollViewport::Delta(moved));
        }
        wanted
    }

    /// How many rows above the live bottom the viewport is.
    pub fn back(&self) -> usize {
        render::display_offset(&self.terminal)
    }

    pub fn handle_scroll(&mut self, scroll: TerminalScroll) -> Option<Vec<u8>> {
        if self.application_scroll_mode() {
            return Some(self.scroll_input(scroll));
        }

        self.scroll_display(scroll.lines);
        None
    }

    pub fn handle_mouse_report(&self, report: TerminalMouseReport) -> Option<Vec<u8>> {
        if !mouse_mode(&self.terminal) || !mode(&self.terminal, Mode::SGR_MOUSE) {
            return None;
        }

        let motion =
            mode(&self.terminal, Mode::BUTTON_MOUSE) || mode(&self.terminal, Mode::ANY_MOUSE);
        if matches!(report.kind, TerminalMouseKind::Drag) && !motion {
            return None;
        }

        Some(sgr_mouse_input(report))
    }

    pub fn paste_input(&self, text: &str) -> Vec<u8> {
        if mode(&self.terminal, Mode::BRACKETED_PASTE) {
            let mut input = Vec::with_capacity(text.len() + 12);
            input.extend_from_slice(b"\x1b[200~");
            input.extend_from_slice(text.as_bytes());
            input.extend_from_slice(b"\x1b[201~");
            input
        } else {
            text.as_bytes().to_vec()
        }
    }

    /// Focus-report bytes for a pane focus transition (`CSI I`/`CSI O`,
    /// private mode 1004): none unless the program asked for them.
    pub fn focus_input(&self, focused: bool) -> Option<Vec<u8>> {
        if !mode(&self.terminal, Mode::FOCUS_EVENT) {
            return None;
        }
        Some(if focused {
            b"\x1b[I".to_vec()
        } else {
            b"\x1b[O".to_vec()
        })
    }

    #[cfg(test)]
    pub fn display_offset(&self) -> usize {
        render::display_offset(&self.terminal)
    }

    #[cfg(test)]
    pub fn alternate_screen(&self) -> bool {
        alternate_screen(&self.terminal)
    }

    #[cfg(test)]
    pub fn snapshot_text(&self) -> String {
        self.snapshot_frame().text()
    }

    pub fn snapshot_frame(&self) -> TerminalFrame {
        if let Some(held) = self.held_frame.borrow().as_ref() {
            return held.clone();
        }
        render::snapshot_frame(
            &self.terminal,
            &self.render,
            self.size.get(),
            self.shaped.get(),
        )
    }

    /// Which characters the rows mark as drawn as shapes rather than from
    /// a font (`TerminalLine::shapes`): a view that draws some of them
    /// itself says which. The rows read from here on are built so.
    pub fn set_drawn_as_shapes(&mut self, shaped: fn(char) -> bool) {
        self.shaped.set(shaped);
        // Rows kept from before were built without it.
        let mut draw = self.render.borrow_mut();
        draw.forget();
    }

    /// The bytes a key writes, in the modes the program has asked for:
    /// the engine's encoder's, from what the wire carries of the key (no
    /// physical key's name; see [`Self::key_stroke`] for a view's own).
    pub fn key_input(
        &self,
        key: KeyCode,
        mods: Modifiers,
        event: KeyEventKind,
        text: Option<&str>,
    ) -> Vec<u8> {
        self.key_stroke(&KeyStroke {
            code: "",
            key,
            modifiers: mods,
            kind: event,
            made: text,
        })
    }

    /// Text with no key behind it (an input method's commit), as the
    /// engine's encoder writes a key it has no name for with that text.
    pub fn text_input(&self, text: &str) -> Vec<u8> {
        self.key_text(text)
    }

    /// The cell of the viewport a point of the wire names.
    fn place(&self, point: TerminalSelectionPoint) -> Point {
        let size = self.size.get();
        Point::Viewport(Coordinate {
            x: point.col.min(size.cols.saturating_sub(1) as usize) as u16,
            y: point.row.min(size.rows.saturating_sub(1) as usize) as u32,
        })
    }

    /// Starts a selection of `kind` at `point`: nothing selected yet for a
    /// plain one, and the word or the line under the point for the others.
    pub fn start_selection(&mut self, point: TerminalSelectionPoint, kind: TerminalSelectionKind) {
        let at = self.place(point);
        let _ = self.terminal.set_selection(None);
        self.anchor = (self.terminal.track_grid_ref(at).ok()).map(|anchor| (anchor, kind));
        let Ok(under) = self.terminal.grid_ref(at) else {
            return;
        };
        let selected = match kind {
            TerminalSelectionKind::Simple => None,
            TerminalSelectionKind::Word => {
                self.terminal.select_word(under).finish().unwrap_or(None)
            }
            TerminalSelectionKind::Line => {
                self.terminal.select_line(under).finish().unwrap_or(None)
            }
        };
        if let Some(selected) = selected {
            let _ = self.terminal.set_selection(Some(selected));
        }
    }

    /// Takes the selection to `point`: from the cell it began in to this
    /// one, both in it, whichever way the drag went.
    pub fn update_selection(&mut self, point: TerminalSelectionPoint) {
        let Some((anchor, kind)) = &self.anchor else {
            return;
        };
        let Ok(Some(began)) = anchor.snapshot(&self.terminal) else {
            return;
        };
        let Ok(reached) = self.terminal.grid_ref(self.place(point)) else {
            return;
        };
        let terminal = &self.terminal;
        let around = |at| match kind {
            TerminalSelectionKind::Simple => None,
            TerminalSelectionKind::Word => terminal.select_word(at).finish().unwrap_or(None),
            TerminalSelectionKind::Line => terminal.select_line(at).finish().unwrap_or(None),
        };
        // By word or by line: from the start of the earlier one's to the
        // end of the later one's.
        let backwards = {
            let at =
                |end: &_| terminal.point_from_grid_ref(*end, libghostty_vt::point::Space::Screen);
            match (at(&began), at(&reached)) {
                (Ok(Some(began)), Ok(Some(reached))) => (reached.y, reached.x) < (began.y, began.x),
                _ => false,
            }
        };
        let (first, last) = match backwards {
            true => (reached, began),
            false => (began, reached),
        };
        let from = around(first).map_or(first, |around| around.start());
        let to = around(last).map_or(last, |around| around.end());
        let _ = terminal.set_selection(Some(Selection::new(terminal, from, to, false)));
    }

    pub fn selected_text(&self) -> Option<String> {
        let selection = self.terminal.selection().ok()??;
        let mut formatter = Formatter::new(&self.terminal).ok()?;
        let _ = formatter.set_selection(Some(selection));
        let _ = formatter.set_format(Format::Plain);
        let _ = formatter.set_unwrap(true);
        let _ = formatter.set_trim(true);
        let length = formatter.format_len().ok()?;
        let mut text = vec![0u8; length];
        let written = formatter.format_buf(&mut text).ok()?;
        text.truncate(written);
        let mut text = String::from_utf8(text).ok()?;
        // A selection by line ends with the line's end.
        if matches!(self.anchor, Some((_, TerminalSelectionKind::Line))) {
            text.push('\n');
        }
        Some(text)
    }

    fn application_scroll_mode(&self) -> bool {
        alternate_screen(&self.terminal) || mouse_mode(&self.terminal)
    }

    fn scroll_input(&self, scroll: TerminalScroll) -> Vec<u8> {
        if mouse_mode(&self.terminal) && mode(&self.terminal, Mode::SGR_MOUSE) {
            return sgr_mouse_wheel_input(
                scroll.lines,
                scroll.point.col.saturating_add(1),
                scroll.point.row.saturating_add(1),
            );
        }

        arrow_scroll_input(scroll.lines)
    }
}

/// A cell's size in pixels, from the whole screen's: what the engine is
/// told, and multiplies back out for a program that asks.
fn cell_pixels(size: TerminalSize) -> (u32, u32) {
    (
        size.pixel_width as u32 / size.cols.max(1) as u32,
        size.pixel_height as u32 / size.rows.max(1) as u32,
    )
}

impl Default for TerminalCore {
    fn default() -> Self {
        Self::new(TerminalSize::default())
    }
}

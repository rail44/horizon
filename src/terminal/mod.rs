//! A terminal on this stack: a real shell's frames drawn by a widget, and
//! the keyboard, the input method, the clipboard, the mouse and the box's
//! size taken to it.
//!
//! The session ([`Session`]) is one of `horizon-terminald`'s. This view turns
//! the document's events into the terminal core's commands and paints its
//! frames.
//! A frame's rows are shaped a row at a time, a row again only when it
//! differs from the one drawn before, and every glyph is put at its cell's
//! place rather than where the font's own advances would put it, so a row
//! holding wide characters stays on the grid.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use horizon_terminal_core::{
    ClipboardDestination, TerminalColorScheme, TerminalCommand, TerminalFrame, TerminalLine,
    TerminalMouseButton, TerminalSelectionPoint, TerminalSize, TerminalUpdate,
};
use horizon_ui::Accessor;

use horizon_components::Drag;
use horizon_theme_css::TerminalLook;
use horizon_ui::effect;
use horizon_ui::{Component, El, InputPurpose, copy, each_layout, el};

mod input;
mod paint;
pub mod plugin;
mod rows;
mod session;
mod shaping;
mod slots;
mod store;

use paint::Screen;
use rows::row_height;
pub use session::{Input, Session};
use shaping::Shaper;

mod styles {
    horizon_ui::css_module! {"
    .terminal { width: 100%; height: 100%; outline: none; }
"}
}

/// Follows a link: whatever the URI is, whoever placed the view says
/// what is done with it.
pub type OpenLink = Rc<dyn Fn(&str)>;

/// What the view and its widget share.
struct State {
    /// Shared with whoever placed the view: the session outlives a view
    /// of it that is closed.
    session: Rc<Session>,
    /// The view is not on the page, and has said so to the session.
    off_the_page: Cell<bool>,
    /// The theme's colors, font and row height, and how many times they
    /// have been given.
    look: RefCell<TerminalLook>,
    restyled: Cell<u64>,
    /// The frame on screen, and its number among the session's.
    frame: RefCell<Option<TerminalFrame>>,
    seen: Cell<u64>,
    /// A cell's width in CSS pixels, and how many columns and rows fit.
    cells: Cell<(f64, usize, usize)>,
    /// A row's height in CSS pixels as the rows are laid out and drawn
    /// ([`row_height`]): the look's line height made a whole number of
    /// device pixels at the display's scale.
    row: Cell<f64>,
    /// Whether the screen was last painted from the rows kept as pixels on
    /// the renderer's device, rather than drawn whole.
    painted_from_kept: Cell<bool>,
    /// How many rows of it were painted into it themselves rather than from
    /// the rows kept: painted again with nothing changed, they are put with
    /// those (`store.rs`).
    painted_beside_kept: Cell<usize>,
    /// Where the box is on the page, in CSS pixels: on a display that is
    /// not at one device pixel to the CSS pixel, the box may start part of
    /// a device pixel in, which what is drawn to whole device pixels
    /// allows for.
    origin: Cell<(f64, f64)>,
    /// What the input method is composing, drawn at the cursor.
    preedit: RefCell<String>,
    focused: Cell<bool>,
    /// What the session last copied, for whoever placed the view to see,
    /// and what it copied that the clipboard has not been given yet.
    copied: RefCell<Option<String>>,
    outgoing: RefCell<Option<String>>,
    /// While the view is back in the history, the part of a row it is into
    /// the top row of its terminal's viewport: the view's place is that
    /// many rows back, less this (`docs/terminal-scrollback-design.md`
    /// §3.1).
    into: Cell<f32>,
    /// The part of a wheel's turn not yet a whole row, for a wheel that
    /// is the program's.
    wheel: Cell<f64>,
    /// The last press that began a selection: when, at which cell, and
    /// how many presses in a row it made.
    clicked: Cell<Option<(std::time::Instant, TerminalSelectionPoint, u8)>>,
    /// The button a press reported to the program is for.
    reporting: Cell<Option<TerminalMouseButton>>,
    /// What a link clicked with Ctrl held (Cmd on macOS) is followed with.
    open_link: Option<OpenLink>,
    /// What follows the pointer from a press in the view.
    drag: Drag,
    /// Whether a button went down here and is still held, and whether what
    /// it drags is a selection (or, otherwise, a report to the program).
    dragging: Cell<Option<bool>>,
}

impl State {
    /// A view of `given`'s session, before anything of it is drawn.
    fn new(given: TerminalView, drag: Drag) -> Self {
        let TerminalView {
            session,
            look,
            open_link,
        } = given;
        let look = look.get_untracked();
        Self {
            session,
            off_the_page: Cell::new(false),
            row: Cell::new(row_height(look.line_height, 1.)),
            painted_from_kept: Cell::new(false),
            painted_beside_kept: Cell::new(0),
            look: RefCell::new(look),
            restyled: Cell::new(0),
            frame: RefCell::new(None),
            seen: Cell::new(0),
            cells: Cell::new((1., 0, 0)),
            origin: Cell::new((0., 0.)),
            preedit: RefCell::new(String::new()),
            focused: Cell::new(false),
            copied: RefCell::new(None),
            outgoing: RefCell::new(None),
            into: Cell::new(0.),
            wheel: Cell::new(0.),
            clicked: Cell::new(None),
            reporting: Cell::new(None),
            open_link,
            drag,
            dragging: Cell::new(None),
        }
    }
}

/// A terminal session, drawn and typed into.
///
/// The session is whoever placed the view's, and outlives it. What the
/// session says of itself (its title, its end) is read from the session
/// (`Session::take_reports`), not from the view.
pub struct TerminalView {
    pub session: Rc<Session>,
    /// The theme's colors, font and row height: the view follows it, and
    /// has the program that asks what the colors are answered with its.
    pub look: Accessor<TerminalLook>,
    /// Follows a link clicked with Ctrl held (Cmd on macOS).
    pub open_link: Option<OpenLink>,
}

impl Component for TerminalView {
    fn view(self) -> El {
        build(self).0
    }
}

/// A way into the view for what is not a prop yet: the shell's commands
/// on it, and its tests' look at what it has drawn.
#[derive(Clone)]
pub struct Terminal {
    state: Rc<State>,
    pub element: El,
}

impl Terminal {
    /// Takes in what the session has produced since the last call: the
    /// newest frame, and its updates. Whether anything came.
    /// Whether the view is on the page. A view off it (its tab is not the
    /// one shown) lets go of the session's own terminal, and asks for it
    /// again when it is back.
    pub fn shown(&self, shown: bool) {
        self.state.shown(shown);
    }

    /// Whether the session has a terminal of its own now.
    pub fn has_a_terminal(&self) -> bool {
        self.state.session.has_a_terminal()
    }

    pub fn pump(&self) -> bool {
        pump(&self.state)
    }

    /// The rows on screen, as text: the live screen's, or while the view
    /// is scrolled back the rows of history it is over.
    pub fn text(&self) -> String {
        let frame = self.state.frame.borrow();
        let lines = frame.as_ref().map(|frame| &frame.lines[..]);
        (lines.into_iter().flatten())
            .map(TerminalLine::plain)
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// How far into its top row the view is scrolled, as a part of a row,
    /// while it is scrolled back.
    pub fn scrolled_into(&self) -> Option<f32> {
        self.state.back_in_history().then(|| self.state.into.get())
    }

    pub fn frame(&self) -> Option<TerminalFrame> {
        self.state.frame.borrow().clone()
    }

    /// Columns and rows.
    pub fn size(&self) -> (usize, usize) {
        let (_, columns, rows) = self.state.cells.get();
        (columns, rows)
    }

    /// What the input method is composing.
    pub fn preedit(&self) -> String {
        self.state.preedit.borrow().clone()
    }

    /// The number, among the session's, of the frame on screen: it moves
    /// when a frame is taken in.
    pub fn frame_number(&self) -> u64 {
        self.state.seen.get()
    }

    /// Whether the screen was last painted from the rows it keeps as pixels
    /// on the renderer's device (`docs/terminal-row-texture-design.md`), as
    /// a renderer on a GPU paints it, rather than drawn whole.
    pub fn painted_from_kept_rows(&self) -> bool {
        self.state.painted_from_kept.get()
    }

    /// How many rows of the screen painted from the rows it keeps were
    /// painted themselves, being new to it.
    pub fn rows_painted_beside_kept(&self) -> usize {
        self.state.painted_beside_kept.get()
    }

    /// Asks the session to copy what is selected.
    pub fn copy_selection(&self) {
        self.state.session.copy_selection();
    }

    /// What the session last copied, taken.
    pub fn take_copied(&self) -> Option<String> {
        self.state.copied.borrow_mut().take()
    }

    /// Who to wake when the session has a frame.
    pub fn set_waker(&self, waker: std::task::Waker) {
        self.state.session.set_waker(waker);
    }
}

impl State {
    fn shown(&self, shown: bool) {
        if shown == self.off_the_page.replace(!shown) {
            match shown {
                true => self.session.show(),
                false => self.session.hide(),
            }
        }
    }

    /// What the frame on screen says of the terminal, `false` before one
    /// has come.
    fn frame_says(&self, says: impl FnOnce(&TerminalFrame) -> bool) -> bool {
        (self.frame.borrow().as_ref()).is_some_and(says)
    }

    /// Whether a program in the terminal asked for the mouse.
    fn mouse_reporting(&self) -> bool {
        self.frame_says(|frame| frame.mouse_reporting)
    }

    /// Whether the terminal has history above the live screen to scroll
    /// back into.
    fn has_history(&self) -> bool {
        self.frame_says(|frame| frame.scrollback_available)
    }

    /// Whether the view is back in the history: the rows it shows are not
    /// the terminal's live ones.
    fn back_in_history(&self) -> bool {
        self.frame_says(|frame| frame.back > 0)
    }
}

fn pump(state: &State) -> bool {
    let mut came = false;
    if let Some((number, frame)) = state.session.frame_after(state.seen.get()) {
        // A program that takes the screen takes it from the history too.
        if !frame.scrollback_available && frame.back > 0 {
            state.session.scroll_back_to(0);
            state.into.set(0.);
        }
        *state.frame.borrow_mut() = Some(frame);
        state.seen.set(number);
        came = true;
    }
    for update in state.session.take_updates() {
        came = true;
        match update {
            TerminalUpdate::Clipboard {
                text,
                destination: ClipboardDestination::Clipboard,
            } => {
                *state.outgoing.borrow_mut() = Some(text.clone());
                *state.copied.borrow_mut() = Some(text);
            }
            TerminalUpdate::Clipboard {
                text,
                destination: ClipboardDestination::Primary,
            } => crate::primary::set(text),
            _ => {}
        }
    }
    came
}

/// Builds the view, with the way into it.
pub fn build(given: TerminalView) -> (El, Terminal) {
    let TerminalView { look, .. } = given;
    let element = el("div").class(styles::TERMINAL).attr("tabindex", "0");
    let state = Rc::new(State::new(given, Drag::on(element)));
    // The session has a terminal of its own while this view is on the
    // page: from here until whoever placed the view says it is off it
    // (`Terminal::shown`), or the view ends.
    state.session.show();
    let shown = horizon_ui::Stored::new(state.clone());
    horizon_ui::on_cleanup(move || {
        shown.try_with(|state| state.shown(false));
    });
    // The colors a program is told when it asks (OSC 4, 10, 11, 12) are
    // the ones it is drawn in, whenever they change.
    let restyled = state.clone();
    effect(move |_| {
        let look = look.get();
        (restyled.session).send(TerminalCommand::SetColorScheme(color_scheme(&look)));
        *restyled.look.borrow_mut() = look;
        restyled.restyled.set(restyled.restyled.get() + 1);
    });

    let (keyed, released, composed, pasted) =
        (state.clone(), state.clone(), state.clone(), state.clone());
    let (pressed, wheeled) = (state.clone(), state.clone());
    let area = state.clone();
    element
        .on("keydown", move |event| input::key_down(&keyed, &event.data))
        .on("keyup", move |event| input::key_up(&released, &event.data))
        .on("composition", move |event| {
            input::composed(&composed, &event.data)
        })
        .on_paste(move |text| input::pasted(&pasted, text))
        .on("pointerdown", move |event| {
            input::pointer_down(&pressed, &event.data)
        })
        .on("wheel", move |event| input::wheel(&wheeled, &event.data))
        // The input method's candidates go by the cursor's cell.
        .takes_text(InputPurpose::Terminal, move || {
            let (width, ..) = area.cells.get();
            let frame = area.frame.borrow();
            let cursor = frame.as_ref()?.cursor?;
            let row = area.row.get();
            Some((
                (cursor.col as f64 * width) as f32,
                (cursor.row as f64 * row) as f32,
                width as f32,
                row as f32,
            ))
        })
        .widget({
            let state = state.clone();
            move || Screen::new(state.clone())
        });

    // The session's frames and updates come in with every layout, and the
    // box's size in cells goes out when it changes.
    let sized = state.clone();
    // A cell's width in CSS pixels, in the look numbered `styled`.
    let measure =
        |look: &TerminalLook| Shaper::with_font(&look.font_family, look.font_size).cell_width(1.);
    let mut cell_width = measure(&state.look.borrow());
    let mut styled = 0;
    each_layout(move |page| {
        pump(&sized);
        if styled != sized.restyled.get() {
            styled = sized.restyled.get();
            cell_width = measure(&sized.look.borrow());
        }
        // Whether the keys come here, asked of the page with each layout:
        // a window that does not have the desktop's focus brings no keys,
        // and nothing tells of the window's.
        let focused = page.has_focus(element) && crate::window::active();
        if focused != sized.focused.replace(focused) {
            if !focused {
                sized.preedit.borrow_mut().clear();
            }
            sized.session.input(Input::Focus(focused));
        }
        if let Some(text) = sized.outgoing.borrow_mut().take() {
            copy(text);
        }
        if let Some(origin) = page.painted_at(element) {
            sized.origin.set(origin);
        }
        let Some(size) = page.size(element) else {
            return;
        };
        let size = kurbo::Size::new(size.0, size.1);
        let row = row_height(sized.look.borrow().line_height, page.scale());
        sized.row.set(row);
        let columns = (size.width / cell_width) as usize;
        let rows = (size.height / row) as usize;
        if (columns, rows) != (sized.cells.get().1, sized.cells.get().2) && columns * rows > 0 {
            sized.cells.set((cell_width, columns, rows));
            (sized.session).send(TerminalCommand::Resize(TerminalSize::new(
                columns as u16,
                rows as u16,
            )));
        }
    });
    (element, Terminal { state, element })
}

/// The colors a program in the terminal is answered with when it asks:
/// those of `look`.
pub fn color_scheme(look: &TerminalLook) -> TerminalColorScheme {
    TerminalColorScheme::from_rgb(look.foreground, look.background, look.cursor, look.ansi)
}

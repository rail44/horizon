//! The terminal view over a real shell on a PTY: what is typed, composed,
//! pasted, dragged and scrolled reaches the shell, and what the shell
//! prints is the view's frame.

use horizon_ui::testing::Driven;
use std::time::{Duration, Instant};

use std::cell::RefCell;
use std::rc::Rc;

use horizon::terminal::{Session, Terminal, TerminalView, build};
use horizon_terminal_core::TerminalSize;
use horizon_terminal_core::TerminalUpdate;
use horizon_theme_css::TerminalLook;
use horizon_theme_css::Theme;
use horizon_ui::App;
use horizon_ui::blitz_traits::events::{
    BlitzImeEvent, BlitzWheelDelta, PointerCoords, UiEventData,
};
use horizon_ui::blitz_traits::shell::{ColorScheme, Viewport};
use horizon_ui::testing::Picture;
use horizon_ui::testing::{Pointer, pointer};
use horizon_ui::{El, Setter, signal};

mod support;

struct Opened {
    app: App,
    terminal: Terminal,
    /// The view's own element.
    root: El,
    /// What the view was given: the session, the look it follows, and
    /// where the links it opened went.
    session: Rc<Session>,
    look: Setter<TerminalLook>,
    opened_urls: Rc<RefCell<Vec<String>>>,
}

fn open() -> Opened {
    open_at("")
}

/// The view in a box with `style`: where on the page it is.
fn open_at(style: &str) -> Opened {
    let session: Rc<Session> = support::shell("sh", TerminalSize::new(80, 24)).into();
    // (Made on the page: a signal is its page's.)
    let mut followed = None;
    let opened_urls = Rc::new(RefCell::new(Vec::new()));
    let (given, log) = (session.clone(), opened_urls.clone());
    let (mut terminal, mut element) = (None, None);
    let app = App::new(900, 540, "Test", "", || {
        let (look, set_look) = signal(Theme::built_in().terminal());
        followed = Some(set_look);
        let (root, state) = build(TerminalView {
            session: given,
            look,
            open_link: Some(Rc::new(move |url| log.borrow_mut().push(url.to_string()))),
        });
        (terminal, element) = (Some(state), Some(root));
        root.focus();
        // The page around the view.
        horizon_ui::el("div")
            .attr("style", "width: 100%; height: 100%;")
            .child(
                horizon_ui::el("div")
                    .attr(
                        "style",
                        format!("height: 100%; box-sizing: border-box; {style}"),
                    )
                    .child(root),
            )
    });
    app.resolve();
    let opened = Opened {
        app,
        terminal: terminal.unwrap(),
        root: element.unwrap(),
        session,
        look: followed.unwrap(),
        opened_urls,
    };
    // The shell's first prompt.
    opened.wait("a prompt", |text| text.trim_end().ends_with('$'));
    opened
}

impl horizon_ui::testing::Driven for Opened {
    fn app(&self) -> &App {
        &self.app
    }

    fn shown(&self) -> String {
        self.terminal.text()
    }
}
impl Opened {
    /// Waits until `met` holds of the screen's text, and gives that text.
    fn wait(&self, what: &str, met: impl Fn(&str) -> bool) -> String {
        self.until(what, || met(&self.terminal.text()));
        self.terminal.text()
    }

    /// As [`Self::wait`], and until the shell is back at its prompt after
    /// it: what is typed next is typed at the prompt, as a person types.
    /// Typed while the command before it still runs, it is echoed at once,
    /// in among what that command writes.
    fn done(&self, what: &str, met: impl Fn(&str) -> bool) -> String {
        self.wait(what, |text| met(text) && text.trim_end().ends_with('$'))
    }

    fn enter(&self) {
        self.key_with(
            keyboard_types::Key::Named(keyboard_types::NamedKey::Enter),
            Default::default(),
        );
    }

    fn run(&self, command: &str) {
        self.type_text(command);
        self.enter();
    }

    fn ime(&self, event: BlitzImeEvent) {
        self.app.dispatch(UiEventData::Ime(event));
    }

    /// The row whose text is exactly `text`.
    fn row_of(&self, text: &str) -> usize {
        (self.terminal.text().lines())
            .position(|line| line == text)
            .unwrap_or_else(|| panic!("no row {text:?} in:\n{}", self.terminal.text()))
    }

    /// The middle of a cell, on the page.
    fn cell(&self, row: usize, column: usize) -> (f32, f32) {
        let document = self.app.document();
        let view = (document.borrow())
            .get_client_bounding_rect(self.root.0)
            .expect("the view's box");
        // As many cells as fit were counted off the box's width: a cell is
        // at most this wide, and the few cells asked for here are within it
        // either way.
        let (columns, _) = self.terminal.size();
        let width = view.width as f32 / (columns as f32 + 0.5);
        (
            view.x as f32 + (column as f32 + 0.5) * width,
            view.y as f32 + (row as f32 + 0.5) * 18.,
        )
    }

    /// A drag along `row` from the cell at `from` to the one at `to`.
    fn select(&self, row: usize, from: usize, to: usize) {
        let (x, y) = self.cell(row, from);
        pointer(&self.app, x, y, Pointer::Move);
        pointer(&self.app, x, y, Pointer::Down);
        let (x, y) = self.cell(row, to);
        pointer(&self.app, x, y, Pointer::Drag);
        pointer(&self.app, x, y, Pointer::Up);
    }

    /// The selection's ends, row and column, as the view's frame has it.
    fn selection(&self) -> Option<((usize, usize), (usize, usize))> {
        let selection = self.terminal.frame()?.selection?;
        Some((
            (selection.start.row, selection.start.col),
            (selection.end.row, selection.end.col),
        ))
    }

    /// What copying the selection takes, once it has been taken.
    fn copied(&self) -> String {
        self.terminal.copy_selection();
        let mut copied = None;
        self.until("what is copied", || {
            copied = self.terminal.take_copied();
            copied.is_some()
        });
        copied.unwrap()
    }

    /// The display as it is set: `width` by `height` device pixels, at
    /// `scale` of them to a CSS pixel.
    fn at_scale(&self, width: u32, height: u32, scale: f32) {
        (self.app.document().borrow_mut()).set_viewport(Viewport::new(
            width,
            height,
            scale,
            ColorScheme::Light,
        ));
        self.settle();
    }

    /// The wheel turned `up` pixels, over the middle of the view.
    fn wheel(&self, up: f64) {
        self.wheel_by(BlitzWheelDelta::Pixels(0., up));
    }

    fn wheel_by(&self, delta: BlitzWheelDelta) {
        horizon_ui::testing::wheel(&self.app, 300., 200., delta);
    }
}

/// What is typed runs, shifted characters and all: the shell does the
/// sum.
#[test]
fn what_is_typed_runs() {
    let opened = open();
    opened.run("echo Sum-$((6*7))");
    opened.wait("the sum", |text| text.contains("Sum-42"));
}

/// `cat` gives back each line, and an arrow reaches the PTY as its escape
/// sequence, which the PTY, reading a line for `cat`, echoes as it came;
/// Ctrl+C ends it, and the shell is there again.
#[test]
fn an_arrow_reaches_the_pty_as_its_sequence_and_a_chord_interrupts() {
    let opened = open();
    opened.run("cat");
    opened.run("again");
    opened.wait("cat's copy", |text| text.matches("again").count() == 2);
    opened.key_with(
        keyboard_types::Key::Named(keyboard_types::NamedKey::ArrowLeft),
        Default::default(),
    );
    opened.wait("the arrow's sequence", |text| text.contains("^[[D"));
    opened.key_with(
        keyboard_types::Key::Character("c".into()),
        keyboard_types::Modifiers::CONTROL,
    );
    // (The shell drops what is typed before it is back at its prompt.)
    opened.wait("the prompt", |text| text.trim_end().ends_with('$'));
    opened.run("echo after-$((1+1))");
    opened.done("the shell again", |text| text.contains("after-2"));
}

/// Backspace takes out what is before the cursor.
#[test]
fn backspace_takes_out_what_is_before_the_cursor() {
    let opened = open();
    opened.type_text("echo abX");
    opened.key_with(
        keyboard_types::Key::Named(keyboard_types::NamedKey::Backspace),
        Default::default(),
    );
    opened.run("cd");
    opened.wait("the edited line", |text| {
        text.lines().any(|line| line == "abcd")
    });
}

#[test]
fn what_the_input_method_composes_is_shown_and_what_it_commits_is_sent() {
    let opened = open();
    opened.type_text("echo ");
    opened.wait("the command", |text| text.contains("echo"));

    opened.ime(BlitzImeEvent::Preedit(
        "にほんご".to_string(),
        Some((0, 12)),
    ));
    assert_eq!(opened.terminal.preedit(), "にほんご");
    // While it composes, a key is the input method's, not the shell's.
    opened.type_text("x");
    opened.ime(BlitzImeEvent::Preedit(String::new(), None));
    opened.ime(BlitzImeEvent::Commit("日本語".to_string()));
    assert_eq!(opened.terminal.preedit(), "");
    opened.enter();
    let text = opened.wait("the committed text, twice", |text| {
        text.matches("日本語").count() == 2
    });
    assert!(!text.contains("にほんご"), "{text}");
    assert!(!text.contains('x'), "{text}");
    assert!(text.lines().any(|line| line == "日本語"), "{text}");
}

#[test]
fn a_paste_goes_to_the_shell() {
    let opened = open();
    opened
        .app
        .dispatch(UiEventData::Paste("echo pasted-$((2*3))".to_string()));
    opened.enter();
    opened.wait("what the pasted command prints", |text| {
        text.contains("pasted-6")
    });
}

#[test]
fn the_shell_is_told_the_size_of_the_box() {
    let opened = open();
    let (columns, rows) = opened.terminal.size();
    assert_eq!(rows, 30);
    assert!((100..=150).contains(&columns), "{columns}");
    opened.run("stty size");
    opened.done("the size", |text| {
        text.lines().any(|line| line == format!("{rows} {columns}"))
    });

    opened.at_scale(600, 360, 1.0);
    let (narrower, shorter) = opened.terminal.size();
    assert_eq!(shorter, 20);
    assert!(narrower < columns);
    opened.run("stty size");
    opened.wait("the new size", |text| {
        text.lines()
            .any(|line| line == format!("{shorter} {narrower}"))
    });
}

#[test]
fn a_drag_selects_cells_and_copying_takes_them() {
    let opened = open();
    opened.run("echo select-me-please");
    opened.wait("the line", |text| {
        text.lines().any(|line| line == "select-me-please")
    });
    let row = opened.row_of("select-me-please");

    opened.select(row, 0, 5);
    opened.until("the selection", || opened.selection().is_some());
    assert_eq!(opened.selection(), Some(((row, 0), (row, 5))));

    // (The chord for it is the shell's: `tests/workspace.rs`.)
    assert_eq!(opened.copied(), "select");
}

#[test]
fn the_wheel_goes_back_through_what_scrolled_off() {
    let opened = open();
    opened.run("seq 1 200");
    opened.wait("the last number", |text| {
        text.lines().any(|line| line == "200")
    });
    assert!(!opened.terminal.text().lines().any(|line| line == "150"));

    // Up by forty rows.
    opened.wheel(40. * 18.);
    opened.wait("what scrolled off", |text| {
        text.lines().any(|line| line == "150") && !text.lines().any(|line| line == "200")
    });
    // The history is scrolled by a part of a row too, with the rows the
    // same.
    assert_eq!(opened.terminal.scrolled_into(), Some(0.));
    let before = opened.terminal.text();
    opened.wheel(9.);
    opened.settle();
    assert_eq!(opened.terminal.scrolled_into(), Some(0.5));
    let nudged = opened.terminal.text();
    assert_eq!(
        nudged.lines().nth(1),
        before.lines().next(),
        "a row further into history at the top, the row that was the top under it"
    );
    opened.wheel(-9.);
    opened.settle();
    assert_eq!(opened.terminal.text(), before);
    // Far up, to the top of the history.
    opened.until("the first numbers", || {
        let top = opened.terminal.text().lines().any(|line| line == "1");
        if !top {
            opened.wheel(20. * 18.);
        }
        top
    });
    // What the shell goes on printing does not move the view.
    let held = opened.terminal.text();
    opened.type_text("echo below");
    opened.enter();
    std::thread::sleep(Duration::from_millis(200));
    opened.settle();
    assert_eq!(opened.terminal.text(), held);

    opened.wheel(-400. * 18.);
    opened.wait("the last number again", |text| {
        text.lines().any(|line| line == "200")
    });
    assert_eq!(opened.terminal.scrolled_into(), None);
}

/// A program that takes the screen (the alternate screen) takes it from
/// the history too: the view back in the history goes to the bottom.
#[test]
fn a_program_taking_the_screen_puts_the_view_back_at_the_bottom() {
    let opened = open();
    opened.run("seq 1 100");
    opened.done("the last number", |text| {
        text.lines().any(|line| line == "100")
    });
    opened.wheel(30. * 18. + 9.);
    opened.until("the history", || opened.terminal.scrolled_into().is_some());
    opened.run(r"printf '\033[?1049htaken'; sleep 1");
    opened.until("the program's screen", || {
        opened.terminal.scrolled_into().is_none() && opened.terminal.text().contains("taken")
    });
}

/// A selection made back in the history is of the rows shown there.
#[test]
fn a_selection_in_the_history_is_of_the_rows_shown() {
    let opened = open();
    opened.run("seq 1 100");
    opened.done("the last number", |text| {
        text.lines().any(|line| line == "100")
    });
    opened.wheel(40. * 18.);
    opened.until("the history", || {
        opened.terminal.text().lines().any(|line| line == "50")
    });
    let row = opened.row_of("50");
    opened.select(row, 0, 1);
    opened.until("the selection", || opened.selection().is_some());
    // Still back in the history, and what is copied is the row shown.
    assert!(opened.terminal.scrolled_into().is_some());
    assert_eq!(opened.copied(), "50");
}

#[test]
fn the_session_says_when_the_shell_has_gone_and_the_view_does_not_take_that() {
    let opened = open();
    let gone = |opened: &Opened| {
        (opened.session.take_reports().iter())
            .any(|report| matches!(report, TerminalUpdate::Exited))
    };
    assert!(!gone(&opened));
    opened.run("exit");
    // (The view takes in what is its own at each layout.)
    opened.until("the shell gone", || gone(&opened));
}

#[test]
fn a_tab_is_a_blank_cell_and_what_follows_it_is_at_the_tab_stop() {
    let opened = open();
    opened.run("printf 'a\\tb\\n'");
    let text = opened.wait("the line", |text| {
        text.lines().any(|line| line.starts_with("a "))
    });
    assert!(text.lines().any(|line| line == "a       b"), "{text}");
    assert!(!text.contains('\t'), "{text}");
}

#[test]
fn the_screen_is_painted_and_not_only_held() {
    let opened = open();
    opened.run("echo painted");
    opened.wait("the line", |text| {
        text.lines().any(|line| line == "painted")
    });
    let picture = horizon_ui::testing::paint(&opened.app);
    // A renderer with no GPU device keeps no rows: the screen is drawn whole.
    assert!(!opened.terminal.painted_from_kept_rows());
    // The screen's own background fills the page, and the text on it is
    // pixels of its foreground.
    let look = Theme::built_in().terminal();
    let colors = picture.colors();
    let of = |color: [u8; 3]| colors.iter().filter(|pixel| **pixel == color).count();
    let filled = of(look.background);
    assert!(
        filled > colors.len() / 2,
        "{filled} of {} pixels are the background",
        colors.len()
    );
    let lit = of(look.foreground);
    assert!(lit > 20, "{lit} pixels of text");

    // Scrolled back by rows and half a row, the history is painted: the
    // rows of numbers, the top one cut by the box's edge.
    opened.run("seq 1 100");
    opened.wait("the last number", |text| {
        text.lines().any(|line| line == "100")
    });
    opened.wheel(40. * 18. + 9.);
    opened.until("half a row into the history", || {
        opened.terminal.scrolled_into() == Some(0.5)
    });
    let picture = horizon_ui::testing::paint(&opened.app);
    let colors = picture.colors();
    let width = picture.width as usize;
    // A glyph's pixels are the foreground at its core and blends toward the
    // background at its edges, in proportions the rasterizer decides: count
    // every pixel nearer the foreground than the background, not only the
    // exact foreground, so the count is the text's and not the antialiasing's.
    let nearer_foreground = |pixel: &[u8; 3]| {
        let distance = |color: [u8; 3]| -> u32 {
            (0..3)
                .map(|channel| u32::from(pixel[channel].abs_diff(color[channel])).pow(2))
                .sum()
        };
        distance(look.foreground) < distance(look.background)
    };
    let text_in = |rows: std::ops::Range<usize>| {
        (colors[rows.start * width..rows.end * width].iter())
            .filter(|pixel| nearer_foreground(pixel))
            .count()
    };
    assert!(text_in(0..picture.height as usize) > 200, "the numbers");
    // The first whole row starts half a row down: its glyphs are in the
    // band a row would not have reached into from the top.
    assert!(text_in(9..27) > text_in(0..9), "a row half a row down");
}

#[test]
fn a_second_press_selects_the_word_and_a_third_the_line() {
    let opened = open();
    opened.run("echo one two three");
    opened.wait("the line", |text| {
        text.lines().any(|line| line == "one two three")
    });
    let row = opened.row_of("one two three");
    let (x, y) = opened.cell(row, 5);
    let press = || {
        pointer(&opened.app, x, y, Pointer::Down);
        pointer(&opened.app, x, y, Pointer::Up);
    };
    // The columns selected in the row, once they are `wanted`.
    let selected = |what: &str, wanted: &dyn Fn(usize, usize) -> bool| {
        opened.until(what, || {
            opened
                .selection()
                .is_some_and(|((at, from), (_, to))| at == row && wanted(from, to))
        });
    };
    pointer(&opened.app, x, y, Pointer::Move);
    press();
    press();
    selected("word", &|from, to| (from, to) == (4, 6));
    press();
    selected("line", &|from, to| from == 0 && to >= 12);
}

/// A press of `button` with `mods` held, at a point of the page.
fn press_with(
    app: &App,
    x: f32,
    y: f32,
    button: horizon_ui::blitz_traits::events::MouseEventButton,
    mods: keyboard_types::Modifiers,
) {
    use horizon_ui::blitz_traits::events::{BlitzPointerEvent, BlitzPointerId, MouseEventButtons};
    let event = |buttons| BlitzPointerEvent {
        id: BlitzPointerId::MOUSE,
        is_primary: true,
        coords: PointerCoords {
            page_x: x,
            page_y: y,
            screen_x: x,
            screen_y: y,
            client_x: x,
            client_y: y,
        },
        button,
        buttons,
        mods,
        details: Default::default(),
        element: Default::default(),
        active_pointers: Default::default(),
    };
    app.dispatch(UiEventData::PointerDown(event(MouseEventButtons::Primary)));
    app.dispatch(UiEventData::PointerUp(event(MouseEventButtons::None)));
}

#[test]
fn a_program_that_asks_the_colors_is_told_the_ones_it_is_drawn_in() {
    let opened = open();
    let look = Theme::built_in().terminal();
    // The answer to OSC 11 comes in as if typed; the tty echoes it.
    opened.run(r"printf '\033]11;?\007'; sleep 0.5");
    let [r, g, b] = look.background;
    let told = format!("11;rgb:{r:02x}{r:02x}/{g:02x}{g:02x}/{b:02x}{b:02x}");
    opened.wait("the background's color", |text| text.contains(&told));

    // (The answer is on the shell's line: Enter has the shell be done
    // with it.)
    opened.enter();
    opened.wait("the shell again", |text| text.trim_end().ends_with('$'));

    // Another look: another answer.
    let mut other = look.clone();
    other.background = [0x12, 0x34, 0x56];
    opened.look.set(other);
    opened.settle();
    opened.run(r"printf '\033]11;?\007'; sleep 0.5");
    opened.wait("the new background's color", |text| {
        text.contains("11;rgb:1212/3434/5656")
    });
}

/// What a link is clicked with to be followed: Cmd on macOS, Ctrl
/// elsewhere.
fn link_key() -> keyboard_types::Modifiers {
    if cfg!(target_os = "macos") {
        keyboard_types::Modifiers::META
    } else {
        keyboard_types::Modifiers::CONTROL
    }
}

#[test]
fn a_link_clicked_with_ctrl_or_cmd_is_opened() {
    use horizon_ui::blitz_traits::events::MouseEventButton;

    let opened = open();
    let opened_urls = opened.opened_urls.clone();
    opened.run(r"printf '\033]8;;https://example.com/x\033\\a-link\033]8;;\033\\ plain\n'");
    opened.wait("the link", |text| {
        text.lines().any(|line| line == "a-link plain")
    });
    let row = opened.row_of("a-link plain");
    let key = link_key();

    // On the link, with the key: opened, and nothing selected.
    let (x, y) = opened.cell(row, 2);
    pointer(&opened.app, x, y, Pointer::Move);
    press_with(&opened.app, x, y, MouseEventButton::Main, key);
    assert_eq!(*opened_urls.borrow(), ["https://example.com/x"]);
    // Beside the link, or without the key: not.
    let (x, y) = opened.cell(row, 9);
    pointer(&opened.app, x, y, Pointer::Move);
    press_with(&opened.app, x, y, MouseEventButton::Main, key);
    let (x, y) = opened.cell(row, 2);
    pointer(&opened.app, x, y, Pointer::Move);
    press_with(
        &opened.app,
        x,
        y,
        MouseEventButton::Main,
        Default::default(),
    );
    // Nor with Super off macOS: the desktop keeps it for itself.
    if !cfg!(target_os = "macos") {
        press_with(
            &opened.app,
            x,
            y,
            MouseEventButton::Main,
            keyboard_types::Modifiers::META,
        );
    }
    assert_eq!(opened_urls.borrow().len(), 1);
}

/// What a link is followed with is whoever placed the view's to say
/// (the shell opens a web page with the desktop and a file with an
/// extension): the view hands over a link of any scheme.
#[test]
fn a_link_of_any_scheme_is_handed_to_whoever_placed_the_view() {
    use horizon_ui::blitz_traits::events::MouseEventButton;

    let opened = open();
    opened.run(
        r"printf '\033]8;;file:///tmp/a.png\033\\a-file\033]8;;\033\\\n\033]8;;vscode://x\033\\a-scheme\033]8;;\033\\\n'",
    );
    opened.wait("the links", |text| {
        text.lines().any(|line| line == "a-file") && text.lines().any(|line| line == "a-scheme")
    });
    for line in ["a-file", "a-scheme"] {
        let (x, y) = opened.cell(opened.row_of(line), 2);
        pointer(&opened.app, x, y, Pointer::Move);
        press_with(&opened.app, x, y, MouseEventButton::Main, link_key());
    }
    assert_eq!(
        *opened.opened_urls.borrow(),
        ["file:///tmp/a.png", "vscode://x"]
    );
}

#[test]
fn a_selection_is_the_primary_selection_and_the_middle_button_pastes_it() {
    use std::sync::Mutex;

    use horizon_ui::blitz_traits::events::MouseEventButton;

    static SET: Mutex<Vec<String>> = Mutex::new(Vec::new());
    static ASKED: Mutex<usize> = Mutex::new(0);
    horizon::primary::connect(
        |text| SET.lock().unwrap().push(text),
        || *ASKED.lock().unwrap() += 1,
    );

    let opened = open();
    opened.run("echo select-me-please");
    opened.wait("the line", |text| {
        text.lines().any(|line| line == "select-me-please")
    });
    let row = opened.row_of("select-me-please");
    opened.select(row, 0, 5);
    opened.until("the primary selection", || {
        SET.lock().unwrap().last().map(String::as_str) == Some("select")
    });

    let (x, y) = opened.cell(row, 5);
    press_with(
        &opened.app,
        x,
        y,
        MouseEventButton::Auxiliary,
        Default::default(),
    );
    assert_eq!(*ASKED.lock().unwrap(), 1);
}

#[test]
fn block_characters_fill_their_cells_with_no_seam_between_them() {
    let opened = open();
    // Two rows of three full blocks, then a row of lower halves, and the
    // art a program draws with such characters.
    opened.run(r"clear; printf '\342\226\210\342\226\210\342\226\210\n\342\226\210\342\226\210\342\226\210\n\342\226\204\342\226\204\342\226\204\n'; printf ' \342\226\220\342\226\233\342\226\210\342\226\210\342\226\210\342\226\234\342\226\214\n\342\226\235\342\226\234\342\226\210\342\226\210\342\226\210\342\226\210\342\226\210\342\226\233\342\226\230\n  \342\226\230\342\226\230 \342\226\235\342\226\235\n'");
    opened.wait("the blocks", |text| text.contains("▘▘ ▝▝"));
    let row = opened.row_of("███");
    let picture = painted(&opened);
    let look = Theme::built_in().terminal();
    let at = |x: usize, y: usize| picture.at(x, y);
    // The box of the six full blocks: from the first cell's left edge to
    // the third's right, two rows tall.
    let (left, top) = opened.cell(row, 0);
    let (right, _) = opened.cell(row, 2);
    let half = (right - left) / 4.;
    // (The cells' edges are on whole pixels: the last column of pixels
    // the estimate reaches may be the next cell's.)
    let (x0, x1) = (
        (left - half).round() as usize,
        (right + half).round() as usize - 1,
    );
    let (y0, y1) = ((top - 9.).round() as usize, (top + 27.).round() as usize);
    let mut other = 0;
    for y in y0..y1 {
        for x in x0..x1 {
            if at(x, y) != look.foreground {
                other += 1;
            }
        }
    }
    assert_eq!(other, 0, "of {} pixels", (x1 - x0) * (y1 - y0));
    // The lower halves under them: the row's top half is the background,
    // its lower half the foreground, across all three cells.
    let middle = (x0 + x1) / 2;
    assert_eq!(at(middle, y1 + 3), look.background);
    assert_eq!(at(middle, y1 + 14), look.foreground);
    assert_eq!(at(x0 + 1, y1 + 14), look.foreground);
    assert_eq!(at(x1 - 2, y1 + 14), look.foreground);
}

#[test]
fn blocks_have_no_seam_in_a_view_that_is_not_on_whole_pixels() {
    // A display that is not at one device pixel to the CSS pixel, and a
    // view whose box starts at an odd CSS pixel: its place on the display
    // is part of a device pixel in, as a pane's beside a split is.
    let scale = 1.5;
    let opened = open_at("padding: 21px 0 0 31px;");
    opened.at_scale(900, 540, scale);
    opened.run(r"clear; printf '\342\226\210\342\226\210\342\226\210\342\226\210\n\342\226\210\342\226\210\342\226\210\342\226\210\n\342\226\210\342\226\210\342\226\210\342\226\210\n'; printf ' \342\226\220\342\226\233\342\226\210\342\226\210\342\226\210\342\226\234\342\226\214\n\342\226\235\342\226\234\342\226\210\342\226\210\342\226\210\342\226\210\342\226\210\342\226\233\342\226\230\n  \342\226\230\342\226\230 \342\226\235\342\226\235\n'");
    opened.wait("the blocks", |text| text.contains("▘▘ ▝▝"));
    let picture = painted(&opened);
    let look = Theme::built_in().terminal();
    let at = |x: usize, y: usize| picture.at(x, y);
    // The blocks' box: where the page is the foreground, in the rows the
    // blocks are in (above the prompt's own text).
    let inked: Vec<(usize, usize)> = (0..105)
        .flat_map(|y| (0..300).map(move |x| (x, y)))
        .filter(|(x, y)| at(*x, *y) == look.foreground)
        .collect();
    let (x0, x1) = (
        inked.iter().map(|(x, _)| *x).min().unwrap(),
        inked.iter().map(|(x, _)| *x).max().unwrap(),
    );
    let (y0, y1) = (
        inked.iter().map(|(_, y)| *y).min().unwrap(),
        inked.iter().map(|(_, y)| *y).max().unwrap(),
    );
    assert!(x1 - x0 > 20 && y1 - y0 > 40, "{x0}..{x1} {y0}..{y1}");
    // Inside it every pixel is the foreground: no line where two cells
    // meet.
    let seams: Vec<(usize, usize)> = (y0..=y1)
        .flat_map(|y| (x0..=x1).map(move |x| (x, y)))
        .filter(|(x, y)| at(*x, *y) != look.foreground)
        .collect();
    assert!(
        seams.is_empty(),
        "{} pixels, the first at {:?}",
        seams.len(),
        seams[0]
    );
}

/// The page painted on the GPU, as the window paints it; with
/// `HORIZON_TEST_DUMP` set, written to that file too, for a person to look
/// at.
fn painted(opened: &Opened) -> Picture {
    let picture =
        horizon_ui::testing::paint_with::<anyrender_vello::VelloImageRenderer>(&opened.app);
    if let Some(path) = std::env::var_os("HORIZON_TEST_DUMP") {
        picture.write_ppm(path);
    }
    picture
}

/// How many pixels of `color` the row of pixels `y` has.
fn of_color_across(picture: &Picture, y: usize, color: [u8; 3]) -> usize {
    (0..picture.width as usize)
        .filter(|x| picture.at(*x, y) == color)
        .count()
}

/// The most pixels of `color` any one row of pixels has, among those of
/// the screen's row `row`.
fn longest_line_of(picture: &Picture, row: usize, color: [u8; 3]) -> usize {
    (row * 18..(row + 1) * 18)
        .map(|y| of_color_across(picture, y, color))
        .max()
        .unwrap_or(0)
}

#[test]
fn text_is_underlined_and_struck_through_in_the_colors_it_was_written_with() {
    let opened = open();
    // Six cells underlined in red, six struck through in blue, six with
    // two lines under them in the text's own color.
    opened.run(
        r"clear; printf '\033[4;58;2;255;0;0munders\033[0m\n\033[9;38;2;0;0;255mstruck\033[0m\n\033[4:2;38;2;0;160;0mdouble\033[0m\n'",
    );
    opened.done("the first rows", |text| {
        text.lines().any(|line| line == "double")
    });
    // (And the other lines there are, for a person to look at.)
    opened.run(
        r"printf '\033[4:3;58;2;255;0;0mcurled\033[0m \033[4:4mdotted\033[0m \033[4:5mdashed\033[0m \033[3mitalic\033[0m\n'",
    );
    opened.wait("the rows", |text| text.contains("dashed italic"));
    let picture = painted(&opened);
    let (first, second) = (opened.cell(0, 0).0, opened.cell(0, 1).0);
    // (A line's two ends are on whole pixels: a pixel short at each.)
    let six_cells = ((second - first) * 6.) as usize - 2;

    let under = longest_line_of(&picture, opened.row_of("unders"), [255, 0, 0]);
    assert!(under >= six_cells, "{under} pixels of a red line");
    let through = longest_line_of(&picture, opened.row_of("struck"), [0, 0, 255]);
    assert!(through >= six_cells, "{through} pixels of a blue line");
    // Two lines: two rows of pixels that are the color all the way across.
    let row = opened.row_of("double");
    let lines = (row * 18..(row + 1) * 18)
        .filter(|y| of_color_across(&picture, *y, [0, 160, 0]) >= six_cells)
        .count();
    assert_eq!(lines, 2, "rows of pixels that are a line");
    // And none where nothing was asked for.
    let plain = longest_line_of(&picture, opened.row_of("double") + 1, [0, 160, 0]);
    assert_eq!(plain, 0);
}

#[test]
fn italics_are_not_drawn_as_upright_text() {
    let opened = open();
    opened.run(r"clear; printf 'llllllll\n\033[3mllllllll\033[0m\n'");
    opened.wait("the rows", |text| {
        text.lines().filter(|line| *line == "llllllll").count() == 2
    });
    let colors = painted(&opened).colors();
    let row = opened.row_of("llllllll");
    let band = |row: usize| &colors[row * 18 * 900..(row + 1) * 18 * 900];
    assert!(band(row) != band(row + 1), "the two rows are the same");
}

#[test]
fn text_leaned_over_for_italics_leans_to_the_right() {
    let opened = open();
    // The fonts for Japanese have no italic of their own: it is leaned
    // over, as the built-in font's own italic leans.
    opened.run(r"clear; printf 'ああああああああ\n\033[3mああああああああ\033[0m\n'");
    opened.wait("the rows", |text| {
        text.lines()
            .filter(|line| *line == "ああああああああ")
            .count()
            == 2
    });
    let picture = painted(&opened);
    let ground = picture.at(899, 0);
    // How far right the ink of a row's top half is of its bottom half's.
    let lean = |row: usize| {
        let middle = |rows: std::ops::Range<usize>| {
            let (sum, count) = rows
                .flat_map(|y| (0..900).map(move |x| (x, y)))
                .filter(|(x, y)| picture.at(*x, *y) != ground)
                .fold((0., 0.), |(sum, count), (x, _)| {
                    (sum + x as f64, count + 1.)
                });
            sum / count
        };
        middle(row * 18..row * 18 + 9) - middle(row * 18 + 9..(row + 1) * 18)
    };
    let row = opened.row_of("ああああああああ");
    let (upright, italic) = (lean(row), lean(row + 1));
    assert!(
        italic > upright + 0.5,
        "upright text leans {upright} pixels and italic text {italic}"
    );
}

#[test]
fn the_colors_a_program_sets_are_the_ones_it_is_drawn_in() {
    let opened = open();
    // The background (OSC 11) and the palette's red (OSC 4).
    opened.run(
        r"clear; printf '\033]11;rgb:10/20/30\007\033]4;1;rgb:aa/bb/cc\007\033[41m      \033[0m\n'; echo set",
    );
    opened.wait("the line", |text| text.lines().any(|line| line == "set"));
    opened.until("the colors set, painted", || {
        let colors = painted(&opened).colors();
        let of = |color: [u8; 3]| colors.iter().filter(|pixel| **pixel == color).count();
        of([0x10, 0x20, 0x30]) > colors.len() / 2 && of([0xaa, 0xbb, 0xcc]) > 6 * 5 * 18
    });
}

/// The view in a part of the page, with page to its right and below, a
/// line on it to select: the view and the line's row.
fn a_view_with_page_around_it() -> (Opened, usize) {
    let opened = open_at("width: 450px; height: 270px;");
    opened.run("echo select-me-please");
    opened.wait("the line", |text| {
        text.lines().any(|line| line == "select-me-please")
    });
    let row = opened.row_of("select-me-please");
    (opened, row)
}

impl Opened {
    /// Once the selection's ends are `wanted`.
    fn selected_from_to(&self, wanted: Option<((usize, usize), (usize, usize))>) {
        self.until("the selection", || self.selection() == wanted);
    }

    /// A drag along `row` begun at the cell at `from` and carried out of
    /// the view, to the right of it and below it.
    fn drag_out_from(&self, row: usize, from: usize) {
        let (x, y) = self.cell(row, from);
        pointer(&self.app, x, y, Pointer::Move);
        pointer(&self.app, x, y, Pointer::Down);
        pointer(&self.app, 700., 400., Pointer::Drag);
    }
}

/// Out of the box, to the right of it and below it: the selection goes to
/// the screen's last cell, the nearest to the pointer.
#[test]
fn a_drag_goes_on_outside_the_view() {
    let (opened, row) = a_view_with_page_around_it();
    let (columns, rows) = opened.terminal.size();
    opened.drag_out_from(row, 2);
    opened.selected_from_to(Some(((row, 2), (rows - 1, columns - 1))));
}

/// The button comes up out there: a move back in, with no button held,
/// selects nothing more.
#[test]
fn a_drag_ends_where_the_button_comes_up_outside_the_view() {
    let (opened, row) = a_view_with_page_around_it();
    let (columns, rows) = opened.terminal.size();
    opened.drag_out_from(row, 2);
    let outside = Some(((row, 2), (rows - 1, columns - 1)));
    opened.selected_from_to(outside);
    pointer(&opened.app, 700., 400., Pointer::Up);
    let (x, y) = opened.cell(row, 9);
    pointer(&opened.app, x, y, Pointer::Move);
    for _ in 0..20 {
        opened.settle();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(opened.selection(), outside);
}

/// A drag back from where it began takes in both its ends.
#[test]
fn a_drag_backwards_takes_in_both_its_ends() {
    let (opened, row) = a_view_with_page_around_it();
    opened.select(row, 8, 4);
    opened.selected_from_to(Some(((row, 4), (row, 8))));
}

#[test]
fn a_notch_of_the_wheel_is_one_report_to_a_program_that_asked_for_the_mouse() {
    let opened = open();
    // A program that asks for the mouse, in SGR's form, and reads what it
    // is sent: the terminal's own echo shows each report as it is written.
    opened.run(r"clear; printf '\033[?1000h\033[?1006h'; cat");
    // The wheel is the program's once the frame the view has says it
    // asked for the mouse: before that it scrolls the history, and nothing
    // is reported. (The program asks some time after the screen is
    // cleared, as long after as the machine takes to start it.)
    opened.until("the mouse asked for", || {
        (opened.terminal.frame()).is_some_and(|frame| frame.mouse_reporting)
    });

    opened.wheel_by(BlitzWheelDelta::Lines(0., 1.));
    opened.wait("the report", |text| text.contains("[<64;"));
    // (Time for more of them to come, were there more.)
    std::thread::sleep(Duration::from_millis(200));
    let text = opened.wait("the report", |text| text.contains("[<64;"));
    assert_eq!(text.matches("[<64;").count(), 1, "in:\n{text}");
}

/// Counts the times it is woken.
struct Woken(std::sync::atomic::AtomicUsize);

impl std::task::Wake for Woken {
    fn wake(self: std::sync::Arc<Self>) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

#[test]
fn the_wheel_in_the_history_has_the_page_drawn_again() {
    use std::sync::atomic::Ordering;

    let opened = open();
    opened.run("seq 1 100");
    opened.wait("the last number", |text| {
        text.lines().any(|line| line == "100")
    });
    // Back into the history.
    opened.wheel(10. * 18.);
    opened.until("the history", || opened.terminal.scrolled_into().is_some());

    // The shell is quiet: nothing arrives to wake the page. A turn of the
    // wheel moves the view through the history, and the page is asked to
    // draw that.
    let woken = std::sync::Arc::new(Woken(Default::default()));
    opened.terminal.set_waker(woken.clone().into());
    std::thread::sleep(Duration::from_millis(100));
    let before = woken.0.load(Ordering::SeqCst);
    opened.wheel(9.);
    assert!(
        woken.0.load(Ordering::SeqCst) > before,
        "the page was not asked to draw the view where the wheel put it"
    );
    opened.settle();
    assert_eq!(opened.terminal.scrolled_into(), Some(0.5));
}

/// More output than a view is sent: the daemon stops sending
/// while the view is behind and sends the terminal's state when it has
/// caught up, and the view ends with the screen the shell has.
#[test]
fn a_flood_of_output_ends_with_the_screen_the_shell_has() {
    let opened = open();
    let states_before = opened.session.states_taken();
    let started = Instant::now();
    // About 5.4 MB: past what a view may be sent and not take in (2 MB)
    // while it takes in nothing, and short enough not to hold the
    // machine's cores from the tests beside it. After it the shell asks
    // the terminal for its status and reads the answer, which the
    // terminal gives once it has read all that came before: only then is
    // the marker made.
    let marker = std::env::temp_dir().join(format!("horizon-flood-{}", std::process::id()));
    let _ = std::fs::remove_file(&marker);
    opened.run(&format!(
        "yes flooding | head -n 600000; stty -echo -icanon min 4 time 0; printf '\\033[5n'; \
         head -c 4 >/dev/null; stty echo icanon; : >'{}'; echo flood-over",
        marker.display()
    ));
    // The view takes nothing in until the terminal has read the whole
    // flood: it falls behind, however fast the machine is.
    while !marker.exists() {
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "the flood was not read"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = std::fs::remove_file(&marker);
    let text = loop {
        opened.app.resolve();
        let text = opened.terminal.text();
        // (The prompt follows the mark, a moment after it.)
        if text.lines().any(|line| line == "flood-over") && text.trim_end().ends_with('$') {
            break text;
        }
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "the flood did not end ({} states, {} bytes taken) in:\n{text}",
            opened.session.states_taken(),
            opened.session.bytes_taken(),
        );
        std::thread::sleep(Duration::from_millis(2));
    };
    let took = started.elapsed();
    // The last of the flood, then the mark, then the prompt.
    let lines: Vec<&str> = text.lines().collect();
    let mark = lines.iter().position(|line| *line == "flood-over").unwrap();
    assert!(mark > 1, "in:\n{text}");
    assert_eq!(lines[mark - 1], "flooding", "in:\n{text}");
    assert!(lines[mark + 1].trim_end().ends_with('$'), "in:\n{text}");
    let again = opened.session.states_taken() - states_before;
    println!(
        "5.4 MB of output in {took:?}; the state was sent again {again} times; {} bytes of output were taken in",
        opened.session.bytes_taken(),
    );
    assert!(again > 0, "the view never fell behind");

    // And the terminal goes on from there: what is typed next runs.
    opened.run("echo after-the-flood");
    opened.wait("the next command", |text| {
        text.lines().any(|line| line == "after-the-flood")
    });
}

/// A synchronized update the program never closes is let go by the
/// daemon's clock, and the view lets go where the daemon did, with no
/// output after it to say so.
#[test]
fn an_update_held_and_never_let_go_is_shown_when_the_daemon_lets_it_go() {
    let opened = open();
    // (`\154` is `l`: the line typed is not the text held.)
    opened.run(r"printf '\033[?2026hhe\154d-text'; sleep 3");
    let started = Instant::now();
    opened.wait("the held text", |text| text.contains("held-text"));
    // Long before `sleep` ends and the prompt comes.
    assert!(started.elapsed() < Duration::from_secs(2));
}

/// The page painted on the GPU with Vello, the way the window paints it:
/// a terminal keeps its rows as pixels on that renderer's device.
fn paint_on_gpu(opened: &Opened, renderer: &mut anyrender_vello::VelloImageRenderer) -> Vec<u8> {
    opened.settle();
    horizon_ui::testing::paint_on(&opened.app, renderer).pixels
}

/// The screen after `change`, painted from the rows a renderer kept of it
/// before (`setup`'s screen painted first) with the rows new to it painted
/// themselves, painted again with nothing changed (those rows kept too),
/// and painted anew on another renderer, at `scale`: all must be the same
/// pixels.
fn kept_rows_paint_what_painting_anew_paints(
    what: &str,
    scale: f32,
    setup: impl Fn(&Opened),
    change: impl Fn(&Opened),
) {
    use anyrender::ImageRenderer as _;

    let opened = open();
    let size = ((900. * scale).round() as u32, (540. * scale).round() as u32);
    opened.at_scale(size.0, size.1, scale);
    setup(&opened);
    let mut kept = anyrender_vello::VelloImageRenderer::new(size.0, size.1);
    paint_on_gpu(&opened, &mut kept);
    change(&opened);
    let terminal = &opened.terminal;
    let with_new = paint_on_gpu(&opened, &mut kept);
    assert!(
        terminal.painted_from_kept_rows() && terminal.rows_painted_beside_kept() > 0,
        "{what} at {scale}: the rows new to the screen painted themselves"
    );
    let all_kept = paint_on_gpu(&opened, &mut kept);
    assert!(
        terminal.painted_from_kept_rows() && terminal.rows_painted_beside_kept() == 0,
        "{what} at {scale}: painted again, every row from those kept"
    );
    // The window lets go of its renderer this way before it takes another
    // (`blitz-shell`'s suspend): what was kept on the one before is gone.
    opened.app.document().borrow_mut().destroy_surfaces();
    let mut another = anyrender_vello::VelloImageRenderer::new(size.0, size.1);
    paint_on_gpu(&opened, &mut another);
    let anew = paint_on_gpu(&opened, &mut another);
    assert!(
        terminal.painted_from_kept_rows() && terminal.rows_painted_beside_kept() == 0,
        "{what} at {scale}: painted anew, then from the rows kept"
    );
    // The rows new to the screen are painted by the page's renderer, which
    // anti-aliases by area here and by 16 samples a pixel in a window, as
    // the store does (`src/terminal/store.rs`): every edge of them is a few
    // shades apart (29 at most, measured), a row in the wrong place or not
    // painted is a whole row's text apart.
    same_pixels(
        &format!("{what} at {scale}, with the new rows"),
        size,
        (&with_new, &anew),
        (48, usize::MAX),
    );
    // Two renderers may differ by a little at a few edges of glyphs: with
    // the glyphs' hinting off they are the same pixels, so what is left is
    // Vello's hinted glyphs, which a renderer that drew other text before
    // draws a shade apart. A row in the wrong slot, or a slot not drawn, is
    // a whole row's text apart.
    same_pixels(
        &format!("{what} at {scale}, all kept"),
        size,
        (&all_kept, &anew),
        (32, 50),
    );
    // Something was painted: the screen's text.
    let look = Theme::built_in().terminal();
    let lit = (anew.as_chunks::<4>().0.iter())
        .filter(|pixel| [pixel[0], pixel[1], pixel[2]] == look.foreground)
        .count();
    assert!(lit > 20, "{what} at {scale}: {lit} pixels of text");
}

/// Asserts `painted` is the pixels of `anew` but for fewer than `fewer`
/// pixels, none of whose channels is more than `apart` from `anew`'s.
fn same_pixels(
    what: &str,
    size: (u32, u32),
    (painted, anew): (&[u8], &[u8]),
    (apart, fewer): (u8, usize),
) {
    let (painted, anew) = (painted.as_chunks::<4>().0, anew.as_chunks::<4>().0);
    let differing: Vec<usize> = (0..painted.len())
        .filter(|at| painted[*at] != anew[*at])
        .collect();
    let first = (differing.first()).map(|at| {
        let place = (at % size.0 as usize, at / size.0 as usize);
        (place, painted[*at], anew[*at])
    });
    let far = (differing.iter()).find(|at| {
        let (painted, anew) = (painted[**at], anew[**at]);
        (0..3).any(|channel| painted[channel].abs_diff(anew[channel]) > apart)
    });
    assert!(
        far.is_none() && differing.len() < fewer,
        "{what}: {} pixels differ, the first (place, painted, anew) {first:?}, one far apart {:?}",
        differing.len(),
        far.map(|at| (painted[*at], anew[*at]))
    );
}

/// Waits for a screen of the numbers 1 to `last`, at the prompt.
fn numbers(opened: &Opened, last: usize) {
    opened.run(&format!("seq 1 {last}"));
    opened.done("the last number", |text| {
        text.lines().any(|line| line == last.to_string())
    });
}

#[test]
fn rows_kept_after_output_scrolls_paint_the_screen_painted_anew() {
    for scale in [1.25, 1.5] {
        kept_rows_paint_what_painting_anew_paints(
            "output that scrolls",
            scale,
            |opened| numbers(opened, 30),
            |opened| {
                opened.run("seq 31 33");
                opened.done("the new numbers", |text| {
                    text.lines().any(|line| line == "33")
                });
            },
        );
    }
}

#[test]
fn rows_kept_after_part_of_the_screen_scrolls_paint_the_screen_painted_anew() {
    for scale in [1.25, 1.5] {
        kept_rows_paint_what_painting_anew_paints(
            "a scroll of part of the screen",
            scale,
            |opened| numbers(opened, 30),
            |opened| {
                // Rows 3 to 12 scroll up by three, the rest stay.
                opened.run(
                    r"printf '\033[3;12r\033[12;1H\n\n\n\033[r\033[99;1H'; echo scrolled-part",
                );
                opened.done("the scroll", |text| {
                    text.lines().any(|line| line == "scrolled-part")
                });
            },
        );
    }
}

#[test]
fn rows_kept_while_scrolled_back_into_a_row_paint_the_history_painted_anew() {
    for scale in [1.25, 1.5] {
        kept_rows_paint_what_painting_anew_paints(
            "history scrolled back",
            scale,
            |opened| numbers(opened, 100),
            |opened| {
                opened.wheel(40. * 18. + 9.);
                opened.until("the history", || {
                    opened
                        .terminal
                        .scrolled_into()
                        .is_some_and(|into| into > 0.)
                });
            },
        );
    }
}

#[test]
fn rows_kept_after_a_selection_paint_the_screen_painted_anew() {
    for scale in [1.25, 1.5] {
        kept_rows_paint_what_painting_anew_paints(
            "a selection",
            scale,
            |opened| {
                opened.run("echo select-me-please");
                opened.done("the line", |text| {
                    text.lines().any(|line| line == "select-me-please")
                });
            },
            |opened| {
                opened.select(opened.row_of("select-me-please"), 0, 5);
                opened.until("the selection", || opened.selection().is_some());
            },
        );
    }
}

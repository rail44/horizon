//! An extension shown in a preview pane from its component's file: its
//! view drawn in this document and driven here, what it asks of the page
//! answered, the file read again when it is replaced, and a call that
//! does not come back ended.
//!
//! The extensions shown are the fixture (`plugins/fixture`), whose views
//! are each there for one thing the host does for a guest, and the
//! components' gallery (`plugins/gallery`). Both are built before these
//! run (`scripts/gate.sh`): `scripts/extensions.sh build`.

use horizon_ui::testing::Driven;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::Waker;
use std::time::{Duration, Instant};

use horizon::background::Background;
use horizon::plugin_host::Limits;
use horizon::preview::{Preview, PreviewView, Target};
use horizon::wake::Wake;
use horizon_theme_css::{Theme, themed};
use horizon_ui::blitz_dom::NodeId;
use horizon_ui::signal;
use horizon_ui::testing::{Pointer, click_at, pointer};
use horizon_ui::{App, Component};

/// The component of the extension in `plugins/<name>`, where cargo builds
/// it.
fn component(name: &str) -> PathBuf {
    let built = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!(
        "target/wasm32-wasip3/debug/horizon_{name}_plugin.wasm"
    ));
    assert!(
        built.is_file(),
        "no {}: run scripts/extensions.sh build",
        built.display()
    );
    built
}

fn fixture() -> PathBuf {
    component("fixture")
}

mod support;

struct Opened {
    app: App,
    preview: Preview,
    /// The element of the view the test checks: what it looks under.
    root: NodeId,
}

/// A preview pane on the extension whose component is at `path`, made on
/// `arguments`, on a page that has the theme and the pane's own rules and
/// none of the view's.
fn open_at(path: &Path, arguments: &[&str]) -> Opened {
    open_with(path, arguments, false, Limits::default())
}

/// Told when what was done off the UI thread has come back.
struct Arrived(AtomicBool);

impl std::task::Wake for Arrived {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::Release);
    }
}

/// [`open_at`]; with `read_first`, the component is compiled and back
/// before the page is first laid out, as when it was compiled before.
fn open_with(path: &Path, arguments: &[&str], read_first: bool, limits: Limits) -> Opened {
    let arrived = Arc::new(Arrived(AtomicBool::new(false)));
    let told = Wake::default();
    told.set(Waker::from(arrived.clone()));
    let mut made = None;
    let app = App::new(600, 500, "Test", horizon_theme_css::CSS, || {
        let (target, set_target) = signal(None);
        let preview = Preview::new(target, Background::new(told), Wake::default());
        let root = PreviewView {
            preview,
            limits,
            wake: Wake::default(),
        }
        .view();
        made = Some((root, preview, set_target));
        themed(Theme::built_in, root)
    });
    let (root, preview, set_target) = made.unwrap();
    // The pane has the keys before its extension is read, as a pane of
    // the shell does: they go on to what the extension shows.
    root.focus();
    set_target.set(Some(Target {
        arguments: arguments
            .iter()
            .map(|argument| argument.to_string())
            .collect(),
        directory: PathBuf::new(),
        path: path.to_path_buf(),
    }));
    let opened = Opened {
        app,
        preview,
        root: root.0,
    };
    // The component is compiled off this thread.
    opened.app.run_effects();
    if read_first {
        let started = Instant::now();
        while !arrived.0.load(Ordering::Acquire) {
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "the component never came back"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    opened.until("the extension", || !opened.all("shown").is_empty());
    opened
}

/// The fixture's view `name`.
fn open(name: &str) -> Opened {
    open_at(&fixture(), &[name])
}

impl horizon_ui::testing::Driven for Opened {
    fn app(&self) -> &App {
        &self.app
    }
}
impl Opened {
    fn text(&self) -> String {
        let document = self.app.document();
        let document = document.borrow();
        document.root_element().text_content()
    }

    fn all(&self, class: &str) -> Vec<NodeId> {
        horizon_ui::testing::find(&self.app, self.root, class)
    }

    /// The titles of the rows the preview shows (a shell around it has
    /// titles of its own).
    fn titles(&self) -> Vec<String> {
        let found: Vec<NodeId> = (self.all("preview").into_iter())
            .flat_map(|preview| horizon_ui::testing::find(&self.app, preview, "title"))
            .collect();
        let document = self.app.document();
        let document = document.borrow();
        (found.into_iter())
            .map(|title| document.get_node(title).unwrap().text_content())
            .collect()
    }

    /// Which of the rows on the page is the selected one.
    fn selected(&self) -> Option<usize> {
        let selected = self.all("selected");
        self.all("row")
            .iter()
            .position(|row| selected.contains(row))
    }
}

#[test]
fn the_keys_reach_an_extension_read_before_the_pane_is_first_drawn() {
    // Compiled before (the cache has it), the extension is placed in the
    // frame the pane is given the keys in: the keys still go on to it.
    let opened = open_with(&fixture(), &["rows"], true, Limits::default());
    opened.until("the rows", || opened.titles().len() == 3);
    opened.character("j");
    assert_eq!(opened.selected(), Some(1));
}

/// How far the fixture's `tail` box says it is scrolled, of how far it
/// can be.
fn scrolled(opened: &Opened) -> Option<(f64, f64)> {
    let text = opened.text();
    let (_, said) = text.split_once("scrolled ")?;
    let (at, end) = said.split_once(" of ")?;
    let end = end.split(|c: char| !c.is_ascii_digit()).next()?;
    Some((at.parse().ok()?, end.parse().ok()?))
}

#[test]
fn the_sizes_of_one_layout_reach_an_extension_together() {
    let opened = open("pair");
    opened.until("both boxes measured", || {
        opened.text().contains("widths 100 100")
    });
    for width in [200, 300, 400] {
        opened.character("j");
        opened.until("both boxes measured again", || {
            opened.text().contains(&format!("widths {width} {width}"))
        });
    }
    assert!(opened.text().contains("apart 0"), "{}", opened.text());
}

#[test]
fn an_extension_follows_how_far_a_box_is_scrolled_and_keeps_it_at_its_end() {
    let opened = open("tail");
    // The box is scrolled to its end as it is first laid out, and the
    // extension is told so.
    opened.until("the box at its end", || {
        scrolled(&opened).is_some_and(|(at, end)| end > 0. && at == end)
    });
    let (_, first) = scrolled(&opened).unwrap();
    // Lines added, it is kept at its new end.
    opened.character("j");
    opened.until("the box at its new end", || {
        scrolled(&opened).is_some_and(|(at, end)| end > first && at == end)
    });
}

/// The fixture's rows, shown.
fn the_rows() -> Opened {
    let opened = open("rows");
    opened.until("the rows", || opened.titles().len() == 3);
    opened
}

/// A view in an extension is drawn in this document, with the extension's
/// style sheet: a row is one line, its tail at the far end of it from its
/// title.
#[test]
fn a_view_in_an_extension_is_drawn_in_this_document_with_its_sheet() {
    let opened = the_rows();
    assert_eq!(opened.titles(), ["first", "second", "third"]);
    assert_eq!(opened.selected(), Some(0));
    let row = opened.all("row")[0];
    let (title, tail) = (opened.all("title")[0], opened.all("tail")[0]);
    let (row, title, tail) = (
        opened.bounds(row),
        opened.bounds(title),
        opened.bounds(tail),
    );
    assert!(tail.0 >= title.0 + title.2, "{title:?} {tail:?}");
    assert!(tail.1 < row.1 + row.3 && title.1 < row.1 + row.3);
    assert!(tail.0 + tail.2 > row.0 + row.2 - 40., "{row:?} {tail:?}");
}

/// Keys reach the extension's handlers, and its effects change the page.
#[test]
fn a_view_in_an_extension_takes_its_keys() {
    let opened = the_rows();
    opened.character("j");
    assert_eq!(opened.selected(), Some(1));
    opened.character("j");
    assert_eq!(opened.selected(), Some(2));
    opened.character("k");
    assert_eq!(opened.selected(), Some(1));
}

/// A click on a view in an extension reaches it: it selects.
#[test]
fn a_click_on_a_view_in_an_extension_reaches_it() {
    let opened = the_rows();
    let (x, y) = opened.middle(opened.all("row")[1]);
    click_at(&opened.app, x, y);
    opened.settle();
    assert_eq!(opened.selected(), Some(1));
}

/// The fixture's `heard` box, and a point in it, 30 across and 20 down.
fn the_heard_box() -> (Opened, NodeId, (f32, f32)) {
    let opened = open("heard");
    opened.until("the box", || opened.all("heard").len() == 1);
    let heard = opened.all("heard")[0];
    let (left, top, _, _) = opened.bounds(heard);
    (opened, heard, (left + 30., top + 20.))
}

/// A wheel, at what the pointer is over: what was turned crosses, which
/// crossed as nothing before.
#[test]
fn an_extension_hears_how_far_the_wheel_turned() {
    use horizon_ui::blitz_traits::events::BlitzWheelDelta;
    let (opened, heard, (x, y)) = the_heard_box();
    horizon_ui::testing::wheel(&opened.app, x, y, BlitzWheelDelta::Pixels(0., 48.));
    opened.until("the wheel heard", || {
        opened.text_of(heard).trim() == "wheel 0 48"
    });
}

/// A press: where in the box it was, without asking the page.
#[test]
fn an_extension_hears_where_in_its_box_a_press_was() {
    let (opened, heard, (x, y)) = the_heard_box();
    pointer(&opened.app, x, y, Pointer::Move);
    pointer(&opened.app, x, y, Pointer::Down);
    opened.until("the press heard", || {
        opened.text_of(heard).trim() == "pressed 30 20"
    });
}

#[test]
fn an_extension_hears_what_is_selected_of_its_own_text() {
    let opened = open("selection");
    opened.until("the words", || opened.all("words").len() == 1);
    assert_eq!(opened.text_of(opened.all("said")[0]), "");
    // "words", selected as a drag over it would.
    let words = horizon_ui::El(opened.all("words")[0]);
    horizon_ui::testing::select(&opened.app, (words, 5), (words, 10));
    opened.until("the selection said", || {
        opened.text_of(opened.all("said")[0]) == "words"
    });
}

/// A PNG three pixels wide and two high: what the clipboard holds, byte
/// for byte.
const PNG: [u8; 74] = [
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 3, 0, 0, 0, 2, 8, 6, 0,
    0, 0, 157, 116, 102, 26, 0, 0, 0, 17, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192, 240, 31,
    134, 25, 144, 57, 0, 155, 126, 11, 245, 114, 176, 185, 60, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66,
    96, 130,
];

/// The fixture's `pasted` field takes an image pasted, with its MIME type
/// and its bytes.
#[test]
fn an_image_pasted_at_a_field_in_an_extension_is_handed_to_it() {
    let opened = open("pasted");
    opened.until("the field that takes an image", || {
        horizon_ui::image_paste::field().is_some()
    });
    let field = horizon_ui::image_paste::field().unwrap();
    assert!(horizon_ui::image_paste::paste(
        field,
        "image/png",
        PNG.to_vec()
    ));
    let hex: String = PNG.iter().map(|byte| format!("{byte:02x}")).collect();
    let said = format!("image/png {hex}");
    opened.until("the image, as it was pasted", || {
        opened.text_of(field).trim() == said
    });
}

/// The focus left the field before the clipboard answered: the image is
/// dropped, and nothing there asks for one any more.
#[test]
fn an_image_pasted_is_not_handed_to_a_field_the_focus_has_left() {
    let opened = open("pasted");
    opened.until("the field that takes an image", || {
        horizon_ui::image_paste::field().is_some()
    });
    let field = horizon_ui::image_paste::field().unwrap();
    let elsewhere = horizon_ui::testing::find_one(&opened.app, opened.root, "elsewhere");
    horizon_ui::El(elsewhere).focus();
    opened.until("the focus elsewhere", || {
        horizon_ui::image_paste::field().is_none()
    });
    assert!(!horizon_ui::image_paste::paste(
        field,
        "image/png",
        PNG.to_vec()
    ));
    opened.settle();
    assert_eq!(opened.text_of(field), "");
}

#[test]
fn the_components_are_drawn_from_an_extension_with_their_sheets() {
    let opened = open_at(&component("gallery"), &[]);
    opened.until("the chips", || opened.all("chip").len() >= 6);
    // A chip's sheet came with it: it has its padding.
    let document = opened.app.document();
    let document = document.borrow();
    let chip = document.get_node(opened.all("chip")[0]).unwrap();
    assert!(chip.final_layout().padding.left > 0.);
}

#[test]
fn a_drag_in_an_extension_s_view_asks_this_page_where_it_is() {
    let opened = open("rows");
    opened.until("the rows", || opened.titles().len() == 3);
    let rows = opened.all("row");
    // The third row, carried over the first: what is under the pointer
    // the extension asks this page.
    let (from_x, from_y) = opened.middle(rows[2]);
    let (to_x, to_y) = opened.middle(rows[0]);
    pointer(&opened.app, from_x, from_y, Pointer::Move);
    pointer(&opened.app, from_x, from_y, Pointer::Down);
    pointer(&opened.app, from_x, from_y - 10., Pointer::Drag);
    pointer(&opened.app, to_x, to_y, Pointer::Drag);
    opened.until("the row under the pointer", || {
        opened.all("under") == vec![rows[0]]
    });
    assert_eq!(opened.all("carried"), vec![rows[2]]);
    // Over another row, that one.
    let (x, y) = opened.middle(rows[1]);
    pointer(&opened.app, x, y, Pointer::Drag);
    opened.until("the other row", || opened.all("under") == vec![rows[1]]);
    pointer(&opened.app, x, y, Pointer::Up);
    opened.until("the row put down", || opened.all("carried").is_empty());
    assert!(opened.all("under").is_empty());
}

/// A view the extension refuses to make a pane on is said, in its own
/// words.
#[test]
fn a_view_the_extension_refuses_is_said_in_the_pane() {
    let opened = open("no-such-view");
    opened.settle();
    let said = opened.all("failed");
    assert_eq!(said.len(), 1);
    assert!(opened.text_of(said[0]).contains("no-such-view"));
}

/// What of the host's whoever shows an extension does not give it is
/// refused, and said: a preview gives no sessions.
#[test]
fn what_whoever_shows_an_extension_does_not_give_it_is_refused_and_said() {
    let opened = open("control");
    opened.until("what it was refused", || !opened.all("failed").is_empty());
    let said = opened.text_of(opened.all("failed")[0]);
    assert!(
        said.contains("the sessions are not given to this plugin"),
        "{said}"
    );
}

/// A file that is not an extension is said, and nothing is shown.
#[test]
fn a_file_that_is_not_an_extension_is_said_in_the_pane() {
    let broken = std::env::temp_dir().join(format!("hzb-broken-{}.wasm", std::process::id()));
    std::fs::write(&broken, b"not a component").unwrap();
    let opened = open_at(&broken, &["rows"]);
    opened.settle();
    assert_eq!(opened.all("failed").len(), 1);
    assert!(opened.all("row").is_empty());
    let _ = std::fs::remove_file(&broken);
}

/// A preview of a copy of the fixture, to replace without touching the
/// build's, its rows shown: the preview, the copy's directory and file.
fn a_preview_of_a_copy() -> (Opened, PathBuf, PathBuf) {
    let copy = std::env::temp_dir().join(format!("hzb-preview-{}", std::process::id()));
    std::fs::create_dir_all(&copy).unwrap();
    let file = copy.join("extension.wasm");
    std::fs::copy(fixture(), &file).unwrap();
    let opened = open_at(&file, &["rows"]);
    opened.until("the rows", || !opened.titles().is_empty());
    (opened, copy, file)
}

/// A build writes the file anew: what was shown stays until the new one is
/// read, and then the new one is shown.
#[test]
fn an_extension_s_file_replaced_is_read_and_shown_again() {
    let (opened, copy, file) = a_preview_of_a_copy();
    let first = opened.all("shown")[0];
    std::fs::copy(fixture(), copy.join("next.wasm")).unwrap();
    std::fs::rename(copy.join("next.wasm"), &file).unwrap();
    opened.until("the file read again", || {
        opened
            .all("shown")
            .first()
            .is_some_and(|shown| *shown != first)
    });
    opened.until("the rows again", || !opened.titles().is_empty());
    assert_eq!(opened.all("shown").len(), 1);
    let _ = std::fs::remove_dir_all(&copy);
}

/// Asked to, a preview reads its file again.
#[test]
fn a_preview_asked_to_reads_its_file_again() {
    let (opened, copy, _) = a_preview_of_a_copy();
    let shown = opened.all("shown")[0];
    opened.preview.reload();
    opened.until("a reload", || {
        opened.all("shown").first().is_some_and(|now| *now != shown)
    });
    let _ = std::fs::remove_dir_all(&copy);
}

#[test]
fn a_call_into_an_extension_that_does_not_come_back_is_ended() {
    // A limit of the test's own: what is checked is that the call is ended
    // at it, not how long the host's own is.
    let limits = Limits {
        call: Duration::from_millis(300),
        ..Limits::default()
    };
    let started = Instant::now();
    let opened = open_with(&fixture(), &["stuck"], false, limits);
    let said = opened.all("failed");
    assert_eq!(said.len(), 1, "{}", opened.text());
    // Ended at the limit, not before it.
    assert!(started.elapsed() >= limits.call);
}

/// What an extension's manifest names in `background` is answered by a
/// second instance of it, off the thread its views are on: work there
/// that goes on without a pause for longer than a call may is not ended,
/// and what it gives reaches the view that waits for it.
#[test]
fn what_an_extension_asks_of_its_background_is_answered_past_the_limit_on_a_call() {
    // (The work goes on for 600 ms: on the view's instance it would be
    // ended, as `stuck` is.)
    let limits = Limits {
        call: Duration::from_millis(300),
        ..Limits::default()
    };
    let opened = open_with(&fixture(), &["summed"], false, limits);
    opened.until("the call made", || opened.text().contains("waiting"));
    opened.until("the sum", || opened.text().contains("summed 45 of 10"));
    assert!(opened.all("failed").is_empty(), "{}", opened.text());
}

/// The instance in the background has no page: what it does to one is
/// refused, and said where the extension is shown.
#[test]
fn an_instance_in_the_background_has_no_page_to_change() {
    let opened = open("drawn-in-background");
    opened.until("what it was refused", || !opened.all("failed").is_empty());
    let said = opened.text_of(opened.all("failed")[0]);
    assert!(
        said.contains("an instance in the background has no page"),
        "{said}"
    );
}

/// The shell, whose panes the previews are in, asked as the command line
/// asks.
struct InTheShell {
    opened: Opened,
    shell: horizon::workspace::Shell,
}

impl InTheShell {
    fn open() -> Self {
        let (app, shell, top) =
            support::open_shell(1200, 800, horizon::workspace::Opening::default());
        let opened = Opened {
            app,
            // (Not these tests': the panes' own are asked of the shell.)
            preview: Preview::new(signal(None).0, Background::default(), Wake::default()),
            // (The shell's: the previews are in its panes.)
            root: top,
        };
        Self { opened, shell }
    }

    /// `horizon new preview <extension.wasm> [<argument>...] [--active]`,
    /// as it reaches the shell.
    fn preview(
        &self,
        path: &Path,
        arguments: &[&str],
        activate: bool,
    ) -> horizon_control::contract::EnvelopeBody {
        use horizon_control::contract::Invoke;
        use horizon_control::host::executor::ControlRequest;
        let mut given = vec![path.to_string_lossy().into_owned()];
        given.extend(arguments.iter().map(|argument| argument.to_string()));
        let answer = self.shell.control(&ControlRequest::Invoke(Invoke {
            command: "new".to_string(),
            args: serde_json::json!({
                "plugin": "preview",
                "arguments": given,
                "activate": activate,
            }),
        }));
        self.opened.settle();
        answer
    }

    /// How many panes are preview panes.
    fn previews(&self) -> usize {
        self.shell.model.with_untracked(|model| {
            (model.all_pane_ids().into_iter())
                .filter(|pane| {
                    (model.pane_plugin(*pane)).is_some_and(|plugin| plugin.name == "preview")
                })
                .count()
        })
    }

    /// A preview pane of the fixture's rows, with the keys.
    fn of_the_rows() -> Self {
        let in_the_shell = Self::open();
        let answer = in_the_shell.preview(&fixture(), &["rows"], true);
        std::assert_matches!(answer, horizon_control::contract::EnvelopeBody::Ok { .. });
        let opened = &in_the_shell.opened;
        opened.until("the rows", || opened.titles().len() == 3);
        in_the_shell
    }
}

/// The control plane shows an extension in a preview pane of the shell,
/// which has the keys: the rows' own move their selection.
#[test]
fn the_control_plane_shows_a_preview_in_a_pane_of_the_shell() {
    let in_the_shell = InTheShell::of_the_rows();
    assert_eq!(in_the_shell.previews(), 1);
    in_the_shell.opened.character("j");
    assert_eq!(in_the_shell.opened.selected(), Some(1));
}

/// The same file again is the same pane's, made on what was asked for.
#[test]
fn a_preview_of_the_same_file_is_the_same_panes_made_on_what_was_asked() {
    let in_the_shell = InTheShell::of_the_rows();
    let answer = in_the_shell.preview(&fixture(), &["selection"], false);
    std::assert_matches!(answer, horizon_control::contract::EnvelopeBody::Ok { .. });
    assert_eq!(in_the_shell.previews(), 1);
    let opened = &in_the_shell.opened;
    opened.until("the other view", || {
        opened.all("words").len() == 1 && opened.titles().is_empty()
    });
}

/// The preview pane's command reads the file again.
#[test]
fn a_preview_panes_command_reads_its_file_again() {
    let in_the_shell = InTheShell::of_the_rows();
    let opened = &in_the_shell.opened;
    let shown = opened.all("shown")[0];
    assert!(in_the_shell.shell.execute_plugin("reload-preview"));
    opened.until("a reload", || {
        opened.all("shown").first().is_some_and(|now| *now != shown)
    });
}

/// What is not a file is refused, and opens nothing.
#[test]
fn a_preview_of_what_is_not_a_file_is_refused() {
    let in_the_shell = InTheShell::open();
    let answer = in_the_shell.preview(Path::new("/no/such/extension.wasm"), &[], false);
    std::assert_matches!(
        answer,
        horizon_control::contract::EnvelopeBody::Error { .. }
    );
    assert_eq!(in_the_shell.previews(), 0);
}

//! The Markdown view: one file read from disk, drawn as running text,
//! with links to other Markdown files followed in place, and read again
//! when it changes on disk.
//!
//! Which file is shown, and the way back, is [`Navigation`]: whoever
//! places the view makes it and gives it, and reads and changes it too
//! (the pane titles itself for the file and keeps it, its `back` goes
//! back). What the view holds besides is what it reads of the file (the
//! parts of the document) and a notice. The elements are built once; each
//! reads the signals it shows. Reading the front matter and resolving
//! links is `horizon-markdown`'s.

use std::path::PathBuf;
use std::rc::Rc;

use horizon_ui::blitz_traits::events::DomEventData;
use horizon_ui::reactive_graph::effect::Effect;
use horizon_ui::reactive_graph::graph::untrack;
use horizon_ui::reactive_graph::signal::RwSignal;
use horizon_ui::reactive_graph::traits::{Get, GetUntracked, Set, Update};
use horizon_ui::{Callable, Callback, Component, El, dispatched, el};

use horizon_components::markdown::{Headings, render};
use horizon_components::{Chip, Notice, Tone};
use horizon_markdown::{LinkTarget, parse, resolve_link};
use keyboard_types::{Key, NamedKey};

const BACK: &str = "Back";
const NO_DOCUMENT: &str = "No document";
const UNSUPPORTED_LINK: &str = "Not a Markdown file";

mod styles {
    horizon_ui::css_module! {"
    .markdown { display: flex; flex-direction: column; height: 100%; min-width: 240px;
                outline: none; background: var(--background); color: var(--text);
                font-family: var(--font-family); font-size: var(--body-size);
                line-height: var(--body-line);
        .header { flex: none; display: flex; flex-direction: column; gap: var(--u8);
                  padding: 0 var(--u16); }
        .header > :first-child { margin-top: var(--u24); }
        .back { align-self: flex-start; padding: 0 var(--u8); border-radius: var(--radius);
                font-size: var(--meta-size); line-height: calc(var(--u4) * 5); color: var(--text-muted);
                cursor: pointer; }
        .back:hover { background: var(--surface-raised); }
        .title { font-size: var(--t1-size); line-height: var(--t1-line); font-weight: 600; }
        .chips { display: flex; flex-wrap: wrap; align-items: center; gap: var(--u4); }
        .notice, .empty, .error { flex: none; padding: var(--u8) var(--u16) 0 var(--u16); }
        .empty, .error { font-size: var(--meta-size); line-height: var(--meta-line);
                         color: var(--text-muted); }
        .error { color: var(--danger); }
        .scroll { flex: 1; min-height: 0; overflow-y: scroll;
                  padding: var(--u24) var(--u16) var(--u32) var(--u16); }
    }
"}
}

/// The file shown, and the files left by following links to it.
#[derive(Clone, Copy)]
pub struct Navigation {
    pub path: RwSignal<Option<PathBuf>>,
    /// The files left by following links, most recent last.
    pub history: RwSignal<Vec<PathBuf>>,
}

impl Navigation {
    /// At `path`, with no way back.
    pub fn new(path: Option<PathBuf>) -> Self {
        Self {
            path: RwSignal::new(path),
            history: RwSignal::new(Vec::new()),
        }
    }

    /// Goes to `path` from the file shown, which is the way back.
    pub fn follow(&self, path: PathBuf) {
        if let Some(current) = self.path.get_untracked() {
            self.history.update(|history| history.push(current));
        }
        self.path.set(Some(path));
    }

    /// Goes back to the file a link was followed from, if there is one.
    pub fn back(&self) {
        let mut previous = None;
        self.history.update(|history| previous = history.pop());
        if let Some(previous) = previous {
            self.path.set(Some(previous));
        }
    }
}

/// A Markdown file, read from disk and read again when it changes. Links
/// to other Markdown files are followed in place, with a way back.
pub struct Markdown {
    /// Which file is shown, and the way back: the view follows it, and
    /// moves it as a link is followed or the way back taken.
    pub navigation: Navigation,
    /// Hands a URL to the desktop.
    pub open_url: Callback<String>,
}

/// What the view keeps: what it read of the file shown.
#[derive(Clone, Copy)]
struct State {
    navigation: Navigation,
    title: RwSignal<Option<String>>,
    fields: RwSignal<Vec<(String, String)>>,
    body: RwSignal<String>,
    error: RwSignal<Option<String>>,
    /// A line under the header: a link the view did not follow.
    notice: RwSignal<Option<String>>,
}

impl State {
    /// Reads the file again.
    fn reload(&self) {
        let Some(path) = self.navigation.path.get_untracked() else {
            return;
        };
        match std::fs::read_to_string(&path) {
            Ok(source) => {
                let document = parse(&source);
                self.error.set(None);
                self.title.set(document.title);
                self.fields.set(document.fields);
                self.body.set(document.body);
            }
            Err(error) => {
                self.error.set(Some(format!("{}: {error}", path.display())));
                self.title.set(None);
                self.fields.set(Vec::new());
                self.body.set(String::new());
            }
        }
    }

    fn follow_link(&self, target: &str, open_url: Callback<String>) {
        let Some(current) = self.navigation.path.get_untracked() else {
            return;
        };
        match resolve_link(&current, target) {
            LinkTarget::Document(path) => {
                if path != current {
                    self.navigation.follow(path);
                }
            }
            LinkTarget::External(url) => open_url.run(url),
            LinkTarget::Unsupported => {
                self.notice
                    .set(Some(format!("{UNSUPPORTED_LINK}: {target}")));
            }
        }
    }
}

impl Component for Markdown {
    /// A change of the file the view shows is read in when the host, which
    /// watches it, says it changed (`files.watch`).
    fn view(self) -> El {
        let Markdown {
            navigation,
            open_url,
        } = self;
        build(navigation, open_url)
    }
}

fn build(navigation: Navigation, open_url: Callback<String>) -> El {
    let state = State {
        navigation,
        title: RwSignal::new(None),
        fields: RwSignal::new(Vec::new()),
        body: RwSignal::new(String::new()),
        error: RwSignal::new(None),
        notice: RwSignal::new(None),
    };

    let header = el("div")
        .class(styles::HEADER)
        .when(
            move || !navigation.history.get().is_empty(),
            move || {
                el("div")
                    .class(styles::BACK)
                    .text(BACK)
                    .on("click", move |_| navigation.back())
            },
        )
        .when(
            move || state.title.get().is_some(),
            move || {
                el("div")
                    .class(styles::TITLE)
                    .text_dyn(move || state.title.get().unwrap_or_default())
            },
        )
        .when(
            move || !state.fields.get().is_empty(),
            move || {
                el("div").class(styles::CHIPS).each(
                    move || state.fields.get(),
                    |field| field.clone(),
                    |(key, value)| {
                        Chip {
                            tone: Tone::Muted,
                            text: &format!("{key} {value}"),
                        }
                        .view()
                    },
                )
            },
        );

    let link_state = state;
    let scroll = el("div").class(styles::SCROLL).each(
        // The whole body again when the text changes: Markdown has no
        // parts that stay the same from one text to the next.
        move || vec![state.body.get()],
        |body| body.clone(),
        move |body| {
            render(
                body,
                Headings::Scaled,
                Rc::new(move |target: &str| link_state.follow_link(target, open_url)),
            )
        },
    );
    // A new file starts at its top, with no notice of the one before, and
    // is the one watched from then on. (The watch is what the effect
    // keeps: the one before it ends when the next takes its place.)
    Effect::new(move |_| {
        let path = navigation.path.get();
        untrack(|| state.notice.set(None));
        scroll.scroll_to(0., 0.);
        let watch = path
            .map(|path| horizon_ui::guest::watch(&path.to_string_lossy(), move || state.reload()));
        // Read again now that it is watched: it was read before it was,
        // and a change between the two would not be seen.
        if watch.is_some() {
            untrack(|| state.reload());
        }
        watch
    });

    let root = el("div").class(styles::MARKDOWN).attr("tabindex", "0");
    root.on("keydown", move |event| {
        let DomEventData::KeyDown(key) = &event.data else {
            return;
        };
        if key.modifiers.ctrl() || key.modifiers.alt() || key.modifiers.meta() {
            return;
        }
        // A line is three of the body's lines; a page most of the box.
        let scroll_by = move |lines: f64, pages: f64| {
            dispatched(move |page| {
                let height = page.size(scroll).map_or(0., |(_, height)| height);
                scroll.scroll_by(0., lines * 26. * 3. + pages * height * 0.8);
            });
        };
        match &key.key {
            Key::Character(character) if character == "j" => scroll_by(1., 0.),
            Key::Character(character) if character == "k" => scroll_by(-1., 0.),
            Key::Character(character) if character == " " => scroll_by(0., 1.),
            Key::Character(character) if character == "h" => navigation.back(),
            Key::Named(NamedKey::ArrowDown) => scroll_by(1., 0.),
            Key::Named(NamedKey::ArrowUp) => scroll_by(-1., 0.),
            Key::Named(NamedKey::PageDown) => scroll_by(0., 1.),
            Key::Named(NamedKey::PageUp) => scroll_by(0., -1.),
            Key::Named(NamedKey::Backspace | NamedKey::ArrowLeft) => navigation.back(),
            _ => {}
        }
    })
    .child(header)
    .when(
        move || state.notice.get().is_some(),
        move || {
            Notice::Muted
                .view()
                .class(styles::NOTICE)
                .text_dyn(move || state.notice.get().unwrap_or_default())
        },
    )
    .when(
        move || navigation.path.get().is_none(),
        || el("div").class(styles::EMPTY).text(NO_DOCUMENT),
    )
    .when(
        move || state.error.get().is_some(),
        move || {
            el("div")
                .class(styles::ERROR)
                .text_dyn(move || state.error.get().unwrap_or_default())
        },
    )
    .child(scroll)
}

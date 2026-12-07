//! The Markdown view: one file read from disk, drawn as running text,
//! with links to other Markdown files followed in place, and read again
//! when it changes on disk.
//!
//! Which file is shown, and whether there is a way back, is whoever
//! places the view's (the pane's): the view shows it, and tells of a link
//! followed and of the way back taken. What the view holds besides is
//! what it read of the file and a notice. The elements are built once; each
//! reads the signals it shows. Reading the front matter and resolving
//! links is `horizon-markdown`'s.

use std::path::PathBuf;

use horizon_ui::Accessor;
use horizon_ui::{Callback, Component, El, Resource, el};
use horizon_ui::{Setter, effect, memo, signal, untrack};

use horizon_components::markdown::{Headings, render};
use horizon_components::{Button, ButtonSize, Chip, Notice, NoticeTone, Tone};
use horizon_markdown::{LinkTarget, parse, resolve_link};
use horizon_ui::keys::Key;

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
        .back { align-self: flex-start; }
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

/// A Markdown file, read from disk and read again when it changes. Links
/// to other Markdown files are followed in place, with a way back.
pub struct Markdown {
    /// The file shown: the view follows it.
    pub path: Accessor<Option<PathBuf>>,
    /// Whether there is a file to go back to.
    pub can_go_back: Accessor<bool>,
    /// Told of a link to another Markdown file followed.
    pub on_follow: Callback<PathBuf>,
    /// Told of the way back taken.
    pub on_back: Callback<()>,
    /// Hands a URL to the desktop.
    pub open_url: Callback<String>,
}

/// What the view read of the file shown, as it last read it.
#[derive(Clone, Default, PartialEq)]
struct Read {
    title: Option<String>,
    fields: Vec<(String, String)>,
    body: String,
    error: Option<String>,
}

/// The file at `path`, as the view reads it.
fn read(path: &std::path::Path) -> Read {
    match std::fs::read_to_string(path) {
        Ok(source) => {
            let document = parse(&source);
            Read {
                title: document.title,
                fields: document.fields,
                body: document.body,
                error: None,
            }
        }
        Err(error) => Read {
            error: Some(format!("{}: {error}", path.display())),
            ..Read::default()
        },
    }
}

/// What the view keeps: what it read of the file shown, and a notice.
#[derive(Clone, Copy)]
struct State {
    path: Accessor<Option<PathBuf>>,
    on_follow: Callback<PathBuf>,
    /// Hands a URL to the desktop.
    open_url: Callback<String>,
    /// The file as last read.
    file: Resource<Read>,
    read: Accessor<Read>,
    /// A line under the header: a link the view did not follow.
    notice: Accessor<Option<String>>,
    /// The notice, with the file it was said on: another file shown has
    /// none.
    set_notice: Setter<Option<(Option<PathBuf>, String)>>,
}

impl State {
    /// Reads the file again.
    fn reload(&self) {
        self.file.refetch();
    }

    fn follow_link(&self, target: &str) {
        let Some(current) = self.path.get_untracked() else {
            return;
        };
        match resolve_link(&current, target) {
            LinkTarget::Document(path) => {
                if path != current {
                    self.on_follow.run(path);
                }
            }
            LinkTarget::External(url) => self.open_url.run(url),
            LinkTarget::Unsupported => {
                self.set_notice.set(Some((
                    Some(current),
                    format!("{UNSUPPORTED_LINK}: {target}"),
                )));
            }
        }
    }
}

impl Component for Markdown {
    /// A change of the file the view shows is read in when the host, which
    /// watches it, says it changed (`files.watch`).
    fn view(self) -> El {
        let Markdown {
            path,
            can_go_back,
            on_follow,
            on_back,
            open_url,
        } = self;
        let file = path.load(|path| {
            let read = path.map(|path| read(&path)).unwrap_or_default();
            async move { read }
        });
        let read = memo(move |_| file.with(|read| read.cloned().unwrap_or_default()));
        let (said, set_notice) = signal(None::<(Option<PathBuf>, String)>);
        let notice = Accessor::from(move || {
            let shown = path.get();
            said.with(|said| {
                (said.as_ref())
                    .filter(|(of, _)| *of == shown)
                    .map(|(_, said)| said.clone())
            })
        });
        let state = State {
            path,
            on_follow,
            open_url,
            file,
            read,
            notice,
            set_notice,
        };
        build(state, can_go_back, on_back)
    }
}

/// The file's header: the way back, the file's title, and its fields.
fn header(state: State, can_go_back: Accessor<bool>, on_back: Callback<()>) -> El {
    let title = move || state.read.with(|read| read.title.clone());
    el("div")
        .class(styles::HEADER)
        .when(
            move || can_go_back.get(),
            move || {
                Button {
                    label: BACK.into(),
                    size: ButtonSize::Small,
                    on_press: Some(Callback::new(move |()| on_back.run(()))),
                    ..Default::default()
                }
                .class(styles::BACK)
            },
        )
        .when(
            move || title().is_some(),
            move || {
                el("div")
                    .class(styles::TITLE)
                    .text(move || title().unwrap_or_default())
            },
        )
        .when(
            move || state.read.with(|read| !read.fields.is_empty()),
            move || {
                el("div").class(styles::CHIPS).children(
                    Accessor::from(move || state.read.with(|read| read.fields.clone())).map_keyed(
                        |item| {
                            let (key, value) = &item.get();
                            Chip {
                                tone: Tone::Muted.into(),
                                text: format!("{key} {value}").into(),
                            }
                            .view()
                        },
                    ),
                )
            },
        )
}

/// A key that scrolls the page by `lines` of the body's, or `pages` of the
/// box's.
fn scroll_by(scroll: El, size: Accessor<Option<(f64, f64)>>, lines: f64, pages: f64) -> impl Fn() {
    move || {
        let height = size.get_untracked().map_or(0., |(_, height)| height);
        scroll.scroll_by(0., lines * 26. * 3. + pages * height * 0.8);
    }
}

/// The view's keys, in the order they are wanted.
fn keys(scroll: El, size: Accessor<Option<(f64, f64)>>, on_back: Callback<()>) -> Vec<Key> {
    vec![
        Key::group("j/k", "scroll")
            .bind("j", scroll_by(scroll, size, 1., 0.))
            .bind("k", scroll_by(scroll, size, -1., 0.))
            .bind("down", scroll_by(scroll, size, 1., 0.))
            .bind("up", scroll_by(scroll, size, -1., 0.)),
        Key::group("space", "a page")
            .bind("space", scroll_by(scroll, size, 0., 1.))
            .bind("pagedown", scroll_by(scroll, size, 0., 1.))
            .bind("pageup", scroll_by(scroll, size, 0., -1.)),
        Key::group("h", "back")
            .bind("h", move || on_back.run(()))
            .bind("backspace", move || on_back.run(()))
            .bind("left", move || on_back.run(())),
    ]
}

fn build(state: State, can_go_back: Accessor<bool>, on_back: Callback<()>) -> El {
    let error = move || state.read.with(|read| read.error.clone());

    let header = header(state, can_go_back, on_back);

    let scroll = el("div").class(styles::SCROLL).children(
        Accessor::from(
            // The whole body again when the text changes: Markdown has no
            // parts that stay the same from one text to the next.
            move || vec![state.read.with(|read| read.body.clone())],
        )
        .map_keyed(move |item| {
            let body = &item.get();
            render(
                body,
                Headings::Scaled,
                Some(Callback::new(move |target: String| {
                    state.follow_link(&target)
                })),
            )
        }),
    );
    // A new file starts at its top, and is the one watched from then on. (The watch is what the effect
    // keeps: the one before it ends when the next takes its place.)
    effect(move |_| {
        let path = state.path.get();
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
    root.keys(keys(scroll, scroll.size(), on_back))
        .child(header)
        .when(
            move || state.notice.get().is_some(),
            move || {
                Notice {
                    tone: NoticeTone::Muted,
                    text: (move || state.notice.get().unwrap_or_default()).into(),
                }
                .class(styles::NOTICE)
            },
        )
        .when(
            move || state.path.get().is_none(),
            || el("div").class(styles::EMPTY).text(NO_DOCUMENT),
        )
        .when(
            move || error().is_some(),
            move || {
                el("div")
                    .class(styles::ERROR)
                    .text(move || error().unwrap_or_default())
            },
        )
        .child(scroll)
}

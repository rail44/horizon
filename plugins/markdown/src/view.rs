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
use horizon_ui::blitz_traits::events::DomEventData;
use horizon_ui::{Callback, Component, El, Resource, dispatched, el};
use horizon_ui::{Setter, effect, memo, signal, untrack};

use horizon_components::markdown::{Headings, render};
use horizon_components::{Chip, Notice, NoticeTone, Tone};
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
    /// The file as last read.
    file: Resource<Read>,
    read: Accessor<Read>,
    /// A line under the header: a link the view did not follow.
    notice: Accessor<Option<String>>,
    set_notice: Setter<Option<String>>,
}

impl State {
    /// Reads the file again.
    fn reload(&self) {
        self.file.refetch();
    }

    fn follow_link(&self, target: &str, open_url: Callback<String>) {
        let Some(current) = self.path.get_untracked() else {
            return;
        };
        match resolve_link(&current, target) {
            LinkTarget::Document(path) => {
                if path != current {
                    self.on_follow.run(path);
                }
            }
            LinkTarget::External(url) => open_url.run(url),
            LinkTarget::Unsupported => {
                self.set_notice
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
        let (notice, set_notice) = signal(None);
        let state = State {
            path,
            on_follow,
            file,
            read,
            notice,
            set_notice,
        };
        build(state, can_go_back, on_back, open_url)
    }
}

fn build(
    state: State,
    can_go_back: Accessor<bool>,
    on_back: Callback<()>,
    open_url: Callback<String>,
) -> El {
    let back = move || on_back.run(());
    let title = move || state.read.with(|read| read.title.clone());
    let error = move || state.read.with(|read| read.error.clone());

    let header = el("div")
        .class(styles::HEADER)
        .when(
            move || can_go_back.get(),
            move || {
                el("div")
                    .class(styles::BACK)
                    .text(BACK)
                    .on("click", move |_| back())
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
                    Accessor::from(move || state.read.with(|read| read.fields.clone())).el_each(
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
        );

    let link_state = state;
    let scroll = el("div").class(styles::SCROLL).children(
        Accessor::from(
            // The whole body again when the text changes: Markdown has no
            // parts that stay the same from one text to the next.
            move || vec![state.read.with(|read| read.body.clone())],
        )
        .el_each(move |item| {
            let body = &item.get();
            render(
                body,
                Headings::Scaled,
                Some(Callback::new(move |target: String| {
                    link_state.follow_link(&target, open_url)
                })),
            )
        }),
    );
    // A new file starts at its top, with no notice of the one before, and
    // is the one watched from then on. (The watch is what the effect
    // keeps: the one before it ends when the next takes its place.)
    effect(move |_| {
        let path = state.path.get();
        untrack(|| state.set_notice.set(None));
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
            Key::Character(character) if character == "h" => back(),
            Key::Named(NamedKey::ArrowDown) => scroll_by(1., 0.),
            Key::Named(NamedKey::ArrowUp) => scroll_by(-1., 0.),
            Key::Named(NamedKey::PageDown) => scroll_by(0., 1.),
            Key::Named(NamedKey::PageUp) => scroll_by(0., -1.),
            Key::Named(NamedKey::Backspace | NamedKey::ArrowLeft) => back(),
            _ => {}
        }
    })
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

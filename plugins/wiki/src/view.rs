//! The wiki view: one page of the project wiki drawn as running text, with
//! each comment thread marked where it points. On a pane wide enough for
//! a margin, threads sit in a column beside the text, each at the top of
//! the block its passage starts in and below the thread before it; on a
//! narrower one they are in the text, after that block.
//!
//! A thread starts closed, as one line (its quote, how many comments,
//! whether an agent is replying), and opens on a click; an open thread
//! holds its field for a reply. Text selected in the page can be
//! commented on, which starts a thread. Threads whose passage left the
//! page are listed after it.
//!
//! Comments are written straight to the page's thread log; the daemon's
//! wiki flow notices them and answers through the thread's session, and
//! lists the comments it is answering beside the log. The page file, the
//! log and that list are watched (by the host, for a guest), so an answer
//! or an edit is drawn.
//!
//! The page as a view reads it is `horizon-wiki`'s `view_model`.
//!
//! There is a second layout, switched to from the header: each thread is
//! only its head line in the page, and the thread or new comment being
//! worked on is in a dialog over the view.
//!
//! Here is the view put together: the header, the page's blocks, the
//! margin and where its items are placed after a layout. What it keeps
//! and what is done to it is `state`, a thread's card and the dialog are
//! `thread`, and the sheet is `styles`. A block's text is the shared
//! Markdown's, its threads' passages highlighted in it.

use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;

use horizon_ui::{Accessor, Keyed};
use horizon_ui::{
    Callback, Component, El, each_layout, el, prevent_default, relayout, stop_propagation,
};
use horizon_ui::{effect, memo, untrack};

use horizon_components::markdown::{self, Headings, Highlight};
use horizon_components::{Button, ButtonSize, Chip, Notice, NoticeTone, Press, Tone, scroll_by};
use horizon_ui::keys::Key;
use horizon_wiki::view_model::{PlacedThread, WikiPage};

mod state;
mod styles;
mod thread;

use state::State;
pub use state::{CommentLayout, Target};
use thread::{composer, dialog, thread, thread_key};

const NO_PAGE: &str = "No wiki page";
const LOADING: &str = "Loading";
const ORPHANS: &str = "No longer in the page";
const COMMENT_ON: &str = "Comment on";
const BACK: &str = "Back";
const COMMENT: &str = "Comment";
const TO_DIALOG: &str = "Comments in a dialog";
const TO_MARGIN: &str = "Comments in the margin";

/// The share of the width the margin takes.
const MARGIN_SHARE: f64 = 0.4;

/// The margin's width for `available` (the width the page's text and its
/// margin share), or `None` when the text beside it would get too narrow.
/// `unit` is what one pixel of the reference type size is drawn as.
fn margin_for(available: f64, unit: f64) -> Option<f64> {
    let margin = (available * MARGIN_SHARE)
        .clamp(240. * unit, 560. * unit)
        .round();
    (available - margin - 24. * unit >= 280. * unit).then_some(margin)
}

/// A page of a project's wiki, with the owner's comment threads anchored
/// in it. Links to other pages are followed in place, with a way back.
pub struct Wiki {
    /// The page's file shown: the view follows it.
    pub path: Accessor<Option<PathBuf>>,
    /// Whether there is a page to go back to.
    pub can_go_back: Accessor<bool>,
    /// Told of a link to another page of the wiki followed.
    pub on_follow: Callback<PathBuf>,
    /// Told of the way back taken.
    pub on_back: Callback<()>,
    /// Hands a URL to the desktop.
    pub open_url: Callback<String>,
}

impl Component for Wiki {
    fn view(self) -> El {
        build(self)
    }
}

#[derive(Clone)]
enum Line {
    Block {
        index: usize,
        key: String,
    },
    /// The offer to comment on what is selected.
    Offer,
    New(Range<usize>),
    Thread {
        placed: Box<PlacedThread>,
        key: String,
    },
    Orphans,
}

/// A line is told apart by what it shows: another is built again.
impl Keyed for Line {
    type Key = String;

    fn key(&self) -> String {
        match self {
            Line::Block { key, .. } => format!("block {key}"),
            Line::Offer => "offer".to_string(),
            Line::New(chars) => format!("new {chars:?}"),
            Line::Thread { key, .. } => format!("thread {key}"),
            Line::Orphans => "orphans".to_string(),
        }
    }
}

/// (As it is told apart.)
impl PartialEq for Line {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

impl Line {
    /// What names the line's place in the margin, whatever it shows there
    /// just now.
    fn slot(&self) -> String {
        match self {
            Line::Thread { placed, .. } => placed.thread.root.id.clone(),
            Line::New(_) | Line::Offer => "starting".to_string(),
            Line::Block { .. } | Line::Orphans => String::new(),
        }
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The threads' passages in `block`, as bytes of its own: the one in focus
/// last, over the others.
fn marks(page: &WikiPage, block: &Range<usize>, focused: Option<&str>) -> Vec<Highlight> {
    let mut marks: Vec<(bool, Highlight)> = (page.threads.iter())
        .filter_map(|placed| {
            let source = placed.source.as_ref()?;
            let (start, end) = (source.start.max(block.start), source.end.min(block.end));
            let lit = focused == Some(placed.thread.root.id.as_str());
            let classes = match lit {
                true => vec![styles::MARK, styles::FOCUSED],
                false => vec![styles::MARK],
            };
            (start < end).then(|| {
                let source = start - block.start..end - block.start;
                (lit, Highlight { source, classes })
            })
        })
        .collect();
    marks.sort_by_key(|(lit, _)| *lit);
    marks.into_iter().map(|(_, mark)| mark).collect()
}

/// What a block's line is told apart by: the block's text, and the threads
/// whose passages are in it, in focus or not.
fn block_key(page: &WikiPage, index: usize, block: &Range<usize>, focused: Option<&str>) -> String {
    let within = page.logical_range(block.clone());
    let marks: Vec<String> = (page.threads.iter())
        .filter_map(|placed| {
            let chars = placed.anchor.range()?;
            let within = within.as_ref()?;
            (chars.start < within.end && within.start < chars.end).then(|| {
                let lit = focused == Some(placed.thread.root.id.as_str());
                format!("{chars:?}{lit}")
            })
        })
        .collect();
    format!("{index} {} {marks:?}", &page.document.body[block.clone()])
}

/// A thread's card as a line. What the card shows is read as it is made.
fn card(state: State, page: &WikiPage, placed: &PlacedThread) -> Line {
    let root = &placed.thread.root.id;
    let in_page = state.layout.get() == CommentLayout::Margin;
    let key = thread_key(
        placed,
        in_page && state.expanded.with(|expanded| expanded.contains(root)),
        state.focused.with(|focused| focused.as_ref() == Some(root)),
        state
            .target
            .with(|target| *target == Some(Target::Thread(root.clone()))),
        placed.replying(&page.replying),
    );
    Line::Thread {
        placed: Box::new(placed.clone()),
        key,
    }
}

/// What starts a comment, as a line: the passage it is on, or the offer to
/// comment on what is selected, and the block it starts in. Read as it is
/// made.
fn starting(state: State, page: &WikiPage) -> Option<(usize, Line)> {
    match state.target.get() {
        // (In the dialog, when that is where comments are written.)
        Some(Target::Selection(_)) if state.layout.get() == CommentLayout::Dialog => None,
        Some(Target::Selection(chars)) => {
            (page.block_of(chars.clone())).map(|block| (block, Line::New(chars)))
        }
        Some(Target::Thread(_)) => None,
        None => (state.selection.get())
            .and_then(|chars| page.block_of(chars))
            .map(|block| (block, Line::Offer)),
    }
}

/// The margin's lines, in the order of their blocks: the threads', and what
/// starts a comment at the block it starts in.
fn margin_lines(state: State, page: Option<&WikiPage>) -> Vec<(usize, Line)> {
    let mut lines: Vec<(usize, Line)> = (page.iter())
        .flat_map(|page| {
            (page.threads.iter())
                .filter_map(|placed| Some((placed.block?, card(state, page, placed))))
        })
        .collect();
    if let Some((block, line)) = page.and_then(|page| starting(state, page)) {
        let at = (lines.iter())
            .position(|(other, _)| *other >= block)
            .unwrap_or(lines.len());
        lines.insert(at, (block, line));
    }
    lines
}

/// Keeps the block of the thread worked on in view: the passage of one
/// being opened, built again for its marks.
fn keep_in_view(state: State, element: El, index: usize) {
    effect(move |_| {
        let worked_on = state.target.with(|target| match target {
            Some(Target::Thread(root)) => Some(root.clone()),
            _ => None,
        });
        let block = worked_on
            .and_then(|root| untrack(|| state.placed(&root)))
            .and_then(|placed| placed.block);
        if block == Some(index) {
            element.scroll_into_view();
        }
    });
}

/// What the dialog is told apart by: the thread or new comment it shows,
/// and what that thread comes to be.
fn dialog_key(state: State) -> Accessor<Vec<String>> {
    Accessor::from(move || {
        let shown = (state.layout.get() == CommentLayout::Dialog)
            .then(|| state.target.get())
            .flatten()
            .zip(state.page.get());
        let key = shown.map(|(target, page)| match target {
            Target::Selection(chars) => format!("new {chars:?}"),
            Target::Thread(root) => {
                let placed = (page.threads.iter()).find(|placed| placed.thread.root.id == root);
                let shows = placed.map(|placed| {
                    (
                        placed.thread.replies.len(),
                        placed.thread.last().id.clone(),
                        placed.replying(&page.replying),
                    )
                });
                format!("thread {root} {shows:?}")
            }
        });
        key.into_iter().collect::<Vec<_>>()
    })
}

/// The page's header: the way back and the way to the other layout, the
/// page's title, and its fields.
fn header(state: State, can_go_back: Accessor<bool>) -> El {
    let bar = el("div")
        .class(styles::BAR)
        .when(
            move || can_go_back.get(),
            move || {
                Button {
                    label: BACK.into(),
                    size: ButtonSize::Small,
                    on_press: Some(Callback::new(move |()| state.back())),
                    ..Default::default()
                }
                .class(styles::BACK)
            },
        )
        .child(el("div").class(styles::SPACE))
        .child(
            Button {
                label: Accessor::from(move || {
                    match state.layout.get() {
                        CommentLayout::Margin => TO_DIALOG,
                        CommentLayout::Dialog => TO_MARGIN,
                    }
                    .to_string()
                }),
                size: ButtonSize::Small,
                on_press: Some(Callback::new(move |()| state.switch_layout())),
                ..Default::default()
            }
            .class(styles::LAYOUT),
        );
    el("div")
        .class(styles::HEADER)
        .child(bar)
        .children(
            Accessor::from(move || {
                let page = state.page.get();
                let title = page.as_ref().and_then(|page| page.document.title.clone());
                title.into_iter().collect::<Vec<_>>()
            })
            .map_keyed(|item| {
                let title = &item.get();
                el("div").class(styles::HEADING).text(title)
            }),
        )
        .children(
            Accessor::from(move || {
                let page = state.page.get();
                let fields: Vec<(String, String)> = page
                    .iter()
                    .flat_map(|page| page.document.fields.clone())
                    .filter(|(key, _)| key != "id")
                    .collect();
                (!fields.is_empty())
                    .then_some(fields)
                    .into_iter()
                    .collect::<Vec<_>>()
            })
            .map_keyed(|item| {
                let fields = &item.get();
                let row = el("div").class(styles::FIELDS);
                for (key, value) in fields {
                    row.child(Chip {
                        tone: Tone::Muted.into(),
                        text: format!("{key} {value}").into(),
                    });
                }
                row
            }),
        )
}

/// After each layout: the page's selected characters, and where each item
/// of the margin goes, at the top of its block or below the item before it.
fn place(
    state: State,
    held: Rc<state::Held>,
    margin: El,
    margin_width: Accessor<Option<f64>>,
    unit_size: Accessor<Option<(f64, f64)>>,
) {
    let selection = horizon_ui::guest::selection();
    each_layout(move |page| {
        if state.page.get_untracked().is_none() {
            return;
        }
        let selected = selection.with_untracked(|given| state.selected(page, given));
        if selected != state.selection.get_untracked() {
            state.set_selection.set(selected);
            relayout();
        }
        let fits = margin_width.get_untracked();
        let scale = unit_size
            .get_untracked()
            .map_or(1., |(width, _)| width / 16.);
        if let Some(column) = fits.and_then(|_| page.bounds(margin)) {
            let (blocks, asides) = (held.blocks.borrow(), held.asides.borrow());
            let mut tops = HashMap::new();
            let mut cursor = 0.;
            for (block, slot) in held.beside.borrow().iter() {
                let Some(item) = asides.get(slot).and_then(|item| page.bounds(*item)) else {
                    continue;
                };
                let beside = (blocks.get(block))
                    .and_then(|block| page.bounds(*block))
                    .map_or(0., |block| (block.y - column.y).max(0.));
                let top = beside.max(cursor);
                cursor = top + item.height + 8. * scale;
                tops.insert(slot.clone(), top);
            }
            let moved = state.tops.with_untracked(|placed| {
                placed.len() != tops.len()
                    || (tops.iter()).any(|(slot, top)| {
                        placed.get(slot).is_none_or(|was| (was - top).abs() > 0.5)
                    })
            });
            if moved || (state.reach.get_untracked() - cursor).abs() > 0.5 {
                state.set_tops.set(tops);
                state.set_reach.set(cursor);
                relayout();
            }
        }
    });
}

/// A key that goes to the next thread, or the one before, around the
/// page's.
fn next_thread(state: State, forward: bool) -> impl Fn() {
    move || {
        let roots: Vec<String> = state.page.get_untracked().map_or_else(Vec::new, |page| {
            (page.threads.iter())
                .map(|placed| placed.thread.root.id.clone())
                .collect()
        });
        if roots.is_empty() {
            return;
        }
        let at = (state.focused.get_untracked())
            .and_then(|root| roots.iter().position(|known| *known == root));
        let next = match (at, forward) {
            (None, true) => 0,
            (None, false) => roots.len() - 1,
            (Some(index), true) => (index + 1) % roots.len(),
            (Some(index), false) => (index + roots.len() - 1) % roots.len(),
        };
        state.focus_thread(roots[next].clone());
    }
}

/// The page's keys, in the order they are wanted.
fn keys(state: State, scroll: El, size: Accessor<Option<(f64, f64)>>) -> Vec<Key> {
    vec![
        Key::when("esc", "cancel", move || {
            state.target.get_untracked().is_some() && {
                state.cancel();
                true
            }
        }),
        Key::new("c", "comment", move || state.comment_on_selection()),
        Key::group("n/p", "next thread")
            .bind("n", next_thread(state, true))
            .bind("p", next_thread(state, false)),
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
            .bind("h", move || state.back())
            .bind("backspace", move || state.back())
            .bind("left", move || state.back()),
    ]
}

/// What the page's measurement decides: a unit of the text's size, the row
/// the text and its margin share, and, from the widths they come to, the
/// margin's width and whether the page has one.
#[derive(Clone, Copy)]
struct Measured {
    /// A unit of the text's size.
    unit: El,
    /// The row the text and the margin share.
    row: El,
    /// What one pixel of the reference type size is drawn as, as laid out.
    unit_size: Accessor<Option<(f64, f64)>>,
    /// The margin's width, where the text beside it has room; none where it
    /// has not.
    margin_width: Accessor<Option<f64>>,
    /// Whether the page has a margin: the margin layout, on a pane wide
    /// enough for one.
    wide: Accessor<bool>,
}

/// Measures the page: a unit of the text's size and the row the text and
/// the margin share, and from the widths they come to, the margin's width,
/// on a pane wide enough for one, and whether there is a margin.
fn measure(state: State) -> Measured {
    // A unit of the text's size, and the row the text and the margin
    // share: the margin's width, on a pane wide enough for one, from the
    // width they share.
    let (unit, row) = (el("div").class(styles::UNIT), el("div").class(styles::ROW));
    let (unit_size, row_size) = (unit.size(), row.size());
    let margin_width = memo(move |_| {
        let scale = unit_size.get().map_or(1., |(width, _)| width / 16.);
        (row_size.get()).and_then(|(width, _)| margin_for(width, scale.max(0.1)))
    });
    let wide = memo(move |_| {
        state.layout.get() == CommentLayout::Margin && margin_width.with(Option::is_some)
    });
    Measured {
        unit,
        row,
        unit_size,
        margin_width,
        wide,
    }
}

/// What one line of the page is drawn as: a block of its text with the
/// threads' passages marked in it, the offer to comment on what is
/// selected, a new comment's card, a thread's card, or the heading of the
/// threads whose passage left the page.
fn draw(state: State, held: Rc<state::Held>, line: &Line) -> El {
    let Some(page) = state.page.get_untracked() else {
        return el("div");
    };
    match line {
        Line::Block { index, .. } => {
            let Some(range) = page.blocks.get(*index).cloned() else {
                return el("div");
            };
            let marks = marks(&page, &range, state.focused.get_untracked().as_deref());
            let on_link = Callback::new(move |target: String| state.follow_link(&target));
            let element = markdown::render_highlighted(
                &page.document.body[range],
                Headings::Scaled,
                Some(on_link),
                &marks,
            )
            .class(styles::BLOCK);
            held.blocks.borrow_mut().insert(*index, element);
            keep_in_view(state, element, *index);
            element
        }
        // (Pressed, not clicked: the press itself would take the
        // selection it is an offer for.)
        Line::Offer => el("div")
            .class(styles::OFFER)
            .child(Button {
                label: COMMENT.into(),
                // (Pressed, not clicked: the click itself would
                // take the selection it is an offer for.)
                press: Press::Down,
                on_press: Some(Callback::new(move |()| {
                    state.comment_on_selection();
                    prevent_default();
                    stop_propagation();
                })),
                ..Default::default()
            })
            .child(el("span").class(styles::KEY).text("c")),
        Line::New(chars) => {
            let quote = one_line(&page.quote_of(chars.clone()));
            el("div")
                .class((styles::NEW, horizon_components::CARD))
                .child(
                    el("div").class(styles::QUOTED).child(
                        el("span")
                            .class(styles::QUOTE)
                            .text(format!("{COMMENT_ON} “{quote}”")),
                    ),
                )
                .child(composer(state))
        }
        Line::Thread { placed, .. } => thread(state, placed, placed.replying(&page.replying)),
        Line::Orphans => el("div").class(styles::ORPHANS).text(ORPHANS),
    }
}

/// Builds the page's text: its blocks in order, each followed, when there
/// is no margin, by what is set after it, each line drawn as [`draw`]
/// draws it.
fn page_text(state: State, held: Rc<state::Held>, wide: Accessor<bool>) -> El {
    // The page's text: its blocks in order, each followed, when there is
    // no margin, by what is set after it.
    let lines = Accessor::from(move || {
        let Some(page) = state.page.get() else {
            return Vec::new();
        };
        let focused = state.focused.get();
        let beginning = (!wide.get()).then(|| starting(state, &page)).flatten();
        let mut lines = Vec::new();
        for (index, block) in page.blocks.iter().enumerate() {
            // The block is drawn again when its text is another, or
            // the passages marked in it are.
            lines.push(Line::Block {
                index,
                key: block_key(&page, index, block, focused.as_deref()),
            });
            if wide.get() {
                continue;
            }
            if let Some((_, line)) = beginning.as_ref().filter(|(at, _)| *at == index) {
                lines.push(line.clone());
            }
            for placed in &page.threads {
                if placed.block == Some(index) {
                    lines.push(card(state, &page, placed));
                }
            }
        }
        lines
    });
    el("div")
        .class(styles::TEXT)
        .children(lines.map_keyed(move |line| draw(state, held.clone(), &line.get())))
}

/// Builds the margin beside the text: its width and how far down its items
/// reach, and the items placed in it after a layout, each at its slot.
fn margin(
    state: State,
    held: Rc<state::Held>,
    wide: Accessor<bool>,
    margin_width: Accessor<Option<f64>>,
) -> El {
    // The margin: what starts a comment and the threads, in the order of
    // their blocks. Each is placed after layout, by its slot.
    let (listing, placing) = (held.clone(), held);
    // (Without a margin the column is of no width, and the row has no gap
    // before it. It is not taken off the page with `display: none`: its
    // items change while it is away, and blitz-dom lays out a box whose
    // children changed while it was not displayed from the children it
    // had.)
    el("div")
        .class(styles::MARGIN)
        .style("width", move || {
            let width = margin_width.get().filter(|_| wide.get());
            format!("{}px", width.unwrap_or(0.))
        })
        .style("min-height", move || {
            let reach = if wide.get() { state.reach.get() } else { 0. };
            format!("{reach}px")
        })
        .children(
            Accessor::from(move || {
                let page = state.page.get().filter(|_| wide.get());
                let lines = margin_lines(state, page.as_deref());
                let beside: Vec<(usize, String)> = (lines.iter())
                    .map(|(block, line)| (*block, line.slot()))
                    .collect();
                // The elements of what left the margin are let go of.
                (listing.asides.borrow_mut())
                    .retain(|slot, _| beside.iter().any(|(_, kept)| kept == slot));
                *listing.beside.borrow_mut() = beside;
                lines.into_iter().map(|(_, line)| line).collect::<Vec<_>>()
            })
            .map_keyed(move |line| {
                let line = line.get();
                let slot = line.slot();
                let at = slot.clone();
                let item = el("div")
                    .class(styles::ASIDE)
                    .style("top", move || {
                        let top = state.tops.with(|tops| tops.get(&at).copied());
                        format!("{}px", top.unwrap_or(0.))
                    })
                    .child(draw(state, placing.clone(), &line));
                placing.asides.borrow_mut().insert(slot, item);
                item
            }),
        )
}

/// Builds what comes after the row: the threads whose passage left the
/// page, under a heading when there are any, each drawn as [`draw`] draws
/// it.
fn orphans(state: State, held: Rc<state::Held>) -> Accessor<Vec<El>> {
    Accessor::from(move || {
        let Some(page) = state.page.get() else {
            return Vec::new();
        };
        let orphans: Vec<Line> = (page.orphans())
            .map(|(_, placed)| card(state, &page, placed))
            .collect();
        let heading = (!orphans.is_empty()).then_some(Line::Orphans);
        heading.into_iter().chain(orphans).collect::<Vec<_>>()
    })
    .map_keyed(move |item| draw(state, held.clone(), &item.get()))
}

/// Builds the view on the page whoever placed it shows: a page's file in a
/// project's wiki.
fn build(given: Wiki) -> El {
    let can_go_back = given.can_go_back;
    let state = State::new(given);
    state.follow_reads();
    let (root, scroll) = (state.element, state.scroll);
    let held = state.held();
    // Each page shown is read and watched from when it is.
    effect(move |_| {
        if state.path.with(Option::is_some) {
            untrack(|| state.show());
        }
    });

    let header = header(state, can_go_back);

    let measured = measure(state);
    let text = page_text(state, held.clone(), measured.wide);

    let margin = margin(state, held.clone(), measured.wide, measured.margin_width);

    measured
        .row
        .class(move || (!measured.wide.get()).then_some(styles::NARROW))
        .child(text)
        .child(margin);
    // After them, the threads whose passage has gone.
    scroll
        .child(measured.unit)
        .child(measured.row)
        .children(orphans(state, held.clone()));

    place(
        state,
        held.clone(),
        margin,
        measured.margin_width,
        measured.unit_size,
    );
    // The elements of blocks that are gone are let go of.
    effect(move |_| {
        let count = state.page.get().map_or(0, |page| page.blocks.len());
        held.blocks.borrow_mut().retain(|index, _| *index < count);
    });

    root.keys(keys(state, scroll, scroll.size()))
        .on("keydown", move |_| state.clock.key_pressed())
        // The dialog, built again when what it shows is other.
        .children(dialog_key(state).map_keyed(move |_| dialog(state)))
        .child(header)
        .when(
            move || state.notice.with(Option::is_some),
            move || {
                Notice {
                    tone: NoticeTone::Muted,
                    text: (move || state.notice.get().unwrap_or_default()).into(),
                }
                .class(styles::NOTICE)
            },
        )
        .children(
            Accessor::from(move || {
                let stated = match (state.path.get(), state.error.get(), state.page.get()) {
                    (None, ..) => Some((NO_PAGE.to_string(), false)),
                    (_, Some(error), _) => Some((error, true)),
                    (_, _, None) => Some((LOADING.to_string(), false)),
                    _ => None,
                };
                stated.into_iter().collect::<Vec<_>>()
            })
            .map_keyed(|item| {
                let (text, error) = &item.get();
                el("div")
                    .class((styles::STATE, error.then_some(styles::ERROR)))
                    .text(text)
            }),
        )
        .child(scroll)
}

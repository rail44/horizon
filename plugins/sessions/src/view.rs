//! The list's view: a project's sessions under its name, each a line of
//! its title, what it is, its state and since when, and a line under it
//! for its words where it has some; a band of the keys under them. What
//! the list does ([`Act`]) is done by its key, by a press on it in the
//! band, or, for what is done to a session, from the menu on the
//! session's row (its `⋯`, or a right-click on the row); a click on a row
//! goes to its session. `/` asks for the field a search is typed into.
//!
//! Before a session is ended the list asks, in an alert dialog where it
//! is seen and answered with the pointer or the keys alike: over the
//! whole workspace from a pane, which is narrow, and over the list itself
//! in the sheet, which is over the workspace already.
//!
//! The list is shown in a pane ([`pane`]), where it stays, and in a sheet
//! over the workspace ([`over`]), which going to a session leaves. The
//! two are the same list ([`list`]) told what differs ([`Shown`]).

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use horizon_components::{
    AlertDialog, Dialog, GivenIcon, Icon, LIST_ROW, MenuButton, MenuItem, MenuLabel, ROW_SELECTED,
    when_keys_leave,
};
use horizon_ui::blitz_traits::events::DomEventData;
use horizon_ui::guest::bindings::horizon::ui::session_control as control;
use horizon_ui::guest::bindings::horizon::ui::sessions::{Attention, Session};
use horizon_ui::guest::bindings::horizon::ui::workspace;
use horizon_ui::guest::{self, Close, CursorTarget, modal};
use horizon_ui::keys::Key;
use horizon_ui::{Accessor, Setter, effect, memo, on_cleanup, signal, untrack};
use horizon_ui::{Callback, Class, Component, El, el};

use crate::list::{self, Group, Row};

mod styles {
    horizon_ui::css_module! {"
    .sessions { position: relative; display: flex; flex-direction: column; height: 100%;
                min-width: 0; outline: none; background: var(--background); color: var(--text);
                font-family: var(--font-family); font-size: var(--body-size);
                line-height: var(--body-line);
        .search { flex: none; height: var(--u32); display: flex; align-items: center;
                  padding: 0 var(--u8); border-bottom: var(--line) solid var(--border); }
        .search > * { flex: 1; min-width: 0; border: none; outline: none; padding: 0;
                      background: none; color: var(--text); font-family: var(--font-family);
                      font-size: var(--body-size); line-height: calc(var(--u4) * 5); }
        .rows { flex: 1; min-height: 0; overflow-y: scroll; padding: var(--u4); }
        .none { padding: var(--u24) var(--u12); text-align: center; color: var(--text-muted); }
        .band { display: flex; align-items: center; gap: var(--u8);
                padding: var(--u8) var(--u8) var(--u4); font-size: var(--meta-size);
                line-height: var(--meta-line); color: var(--text-muted); }
        .row { display: flex; align-items: flex-start; box-sizing: border-box;
               padding: var(--u4) var(--u8) var(--u4) 0;
               cursor: pointer; }
        /* The menu, and since when under it. */
        .side { flex: none; align-self: stretch; display: flex; flex-direction: column;
                align-items: flex-end; justify-content: space-between;
                margin-left: var(--u8); }
        .actions { opacity: 0; }
        .row:hover .actions, .row.show-actions .actions { opacity: 1; }
        .lead { flex: none; display: flex; width: var(--u16); color: var(--text-muted); }
        .lead.warning { color: var(--chip-warning-text); }
        .lead.accent { color: var(--chip-accent-text); }
        .lead.info { color: var(--chip-info-text); }
        .lead.danger { color: var(--chip-danger-text); }
        /* At work, its icon turns. */
        .turning { animation: turn 1s linear infinite; }
        .label { flex: 1; min-width: 0; display: flex; flex-direction: column; }
        .line { display: flex; align-items: center; gap: var(--u8); min-width: 0; }
        .title { flex: 0 1 auto; min-width: 0; overflow: hidden; white-space: nowrap;
                 text-overflow: ellipsis; }
        .title.away { color: var(--text-muted); }
        .time { text-align: right; white-space: nowrap;
                font-size: var(--micro-size); line-height: var(--micro-line);
                color: var(--text-muted); }
        .under { flex: 1; min-width: 0; overflow: hidden; white-space: nowrap;
                 text-overflow: ellipsis; font-size: var(--meta-size);
                 line-height: var(--meta-line); color: var(--text-muted); }
    }
    /* Over the workspace, as large as the shell's lists there are. */
    .over { width: 560px; max-height: 400px; display: flex; flex-direction: column; }
    .over > .sessions { flex: 1; min-height: 0; }
    @keyframes turn { to { transform: rotate(1turn); } }
    "}
}

/// What the list does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    /// Goes to the chosen session.
    GoTo,
    /// Opens a terminal where the chosen session works.
    Terminal,
    /// Asks whether to end the chosen session.
    Terminate,
    /// Asks whether to end the chosen session and those derived from it.
    TerminateDerived,
    /// Chooses the next session that waits.
    NextWaiting,
    /// Asks for the search's field.
    Search,
}

/// What a row's menu does to its session, in order.
const ON_A_ROW: [Act; 4] = [
    Act::GoTo,
    Act::Terminal,
    Act::Terminate,
    Act::TerminateDerived,
];

impl Act {
    /// The key that does it.
    fn key(self) -> &'static str {
        match self {
            Self::GoTo => "Enter",
            Self::Terminal => "t",
            Self::Terminate => "x",
            Self::TerminateDerived => "X",
            Self::NextWaiting => "n",
            Self::Search => "/",
        }
    }

    /// What a row's menu calls it.
    fn named(self) -> &'static str {
        match self {
            Self::GoTo => "Go to",
            Self::Terminal => "Open a terminal there",
            Self::Terminate => "Terminate",
            Self::TerminateDerived => "Terminate with derived",
            Self::NextWaiting => "Next waiting",
            Self::Search => "Search",
        }
    }
}

/// Does an act.
type Run = Callback<Act>;

/// What differs with where the list is shown.
struct Shown {
    /// Whether the list asks over the whole workspace before it ends a
    /// session; where it does not, it asks over itself.
    asks_over_the_workspace: bool,
    /// Whether Escape takes a search back. Where it does not, Escape is
    /// passed on.
    escape_takes_a_search_back: bool,
    /// Done once a session is gone to, or a terminal opened where one
    /// works.
    gone: Callback<()>,
}

/// The list as a pane shows it: it stays as sessions are gone to, and
/// Escape takes a search back.
pub fn pane() -> El {
    list(Shown {
        asks_over_the_workspace: true,
        escape_takes_a_search_back: true,
        gone: Callback::new(|_| {}),
    })
}

/// The list in a sheet over the workspace: going to a session leaves it,
/// and Escape is the sheet's, which leaves it too.
pub fn over(close: Close) -> El {
    let list = list(Shown {
        asks_over_the_workspace: false,
        escape_takes_a_search_back: false,
        gone: Callback::new(move |_| close.close()),
    });
    el("div").class(styles::OVER).child(list)
}

/// What the list asks before it ends anything.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Asked {
    session: String,
    title: String,
    /// How many sessions derived from it end with it, where they do.
    derived: Option<usize>,
}

/// A question is what it asks: another is another dialog.
impl horizon_ui::Keyed for Asked {
    type Key = Self;

    fn key(&self) -> Self {
        self.clone()
    }
}

impl Asked {
    /// The dialog that asks it: `answered` hears whether the session is
    /// to end, once it is answered.
    fn dialog(&self, answered: Callback<bool>) -> El {
        let (title, description) = match self.derived {
            Some(derived) => (
                format!(
                    "Terminate “{}” and the {derived} derived from it?",
                    self.title
                ),
                "It ends what runs in them.",
            ),
            None => (
                format!("Terminate “{}”?", self.title),
                "It ends what runs in it.",
            ),
        };
        AlertDialog {
            title: title.into(),
            description: description.into(),
            action: "Terminate".into(),
            action_key: Some("y".to_string()),
            cancel: "Keep".into(),
            danger: true,
            on_action: Callback::new(move |_| answered.run(true)),
            on_cancel: Callback::new(move |_| answered.run(false)),
        }
        .view()
    }
}

#[derive(Clone, Copy)]
struct State {
    sessions: Accessor<Vec<Session>>,
    /// What a search is for; nothing where none is made.
    query: Accessor<String>,
    set_query: Setter<String>,
    /// Whether the search's field has the keys.
    searching: Accessor<bool>,
    set_searching: Setter<bool>,
    /// Sets the session chosen, by what the host names it: by a key, a
    /// press, or the workspace followed.
    set_picked: Setter<Option<String>>,
    /// The chosen session: the one picked while the list shows it, and
    /// where it has gone, what took its place.
    chosen: Accessor<Option<String>>,
    asked: Accessor<Option<Asked>>,
    set_asked: Setter<Option<Asked>>,
    /// The time the rows' times are told from: read again as the sessions
    /// change, and as a key is pressed.
    now: Accessor<u64>,
    /// When a key was last pressed.
    set_pressed: Setter<u64>,
}

fn now_ms() -> u64 {
    (SystemTime::now().duration_since(UNIX_EPOCH)).map_or(0, |since| since.as_millis() as u64)
}

impl State {
    fn chosen_session(&self) -> Option<Session> {
        let chosen = self.chosen.get_untracked()?;
        (self.sessions.get_untracked().into_iter()).find(|session| session.id == chosen)
    }

    /// How many sessions were derived from `session`, however far down.
    fn derived_from(&self, session: &str) -> usize {
        let sessions = self.sessions.get_untracked();
        let mut found = vec![session.to_string()];
        let mut at = 0;
        while at < found.len() {
            for other in &sessions {
                if other.parent.as_deref() == Some(found[at].as_str()) && !found.contains(&other.id)
                {
                    found.push(other.id.clone());
                }
            }
            at += 1;
        }
        found.len() - 1
    }
}

/// The color a session's state is said in.
fn tone(session: &Session) -> Class {
    match session
        .activity
        .as_ref()
        .and_then(|activity| activity.attention)
    {
        Some(Attention::Failed) => styles::DANGER,
        Some(Attention::Unseen) => styles::ACCENT,
        Some(_) => styles::WARNING,
        None => styles::INFO,
    }
}

/// A session's row (`this`). It is made once for a session and follows
/// what the session comes to be. A click goes to the session; its menu, on its `⋯`
/// or a right-click, does the rest to it. `within` is the list's scrolled
/// element, which the menu stays inside.
fn row(state: State, this: Accessor<Row>, run: Run, within: El) -> El {
    let id = this.with_untracked(|row| row.session.id.clone());
    let said = move |say: fn(&Session) -> String| move || this.with(|row| say(&row.session));
    let chosen = id.clone();
    let is_chosen = move || state.chosen.get().as_deref() == Some(chosen.as_str());
    let kept = is_chosen.clone();
    let detail = move || this.with(|row| row.session.activity.as_ref()?.detail.clone());
    let picked = id.clone();
    // The menu opens on the chosen session, from the row too (a
    // right-click).
    let element = el("div");
    let opened = id.clone();
    // "With derived" is offered where some are derived from the session.
    let derived = id.clone();
    let has_derived = move || {
        state.sessions.with(|_| ());
        state.derived_from(&derived) > 0
    };
    // What the menu offers, as the session is now.
    let acts = move || -> Vec<Act> {
        let has_derived = has_derived();
        (ON_A_ROW.into_iter())
            .filter(|act| *act != Act::TerminateDerived || has_derived)
            .collect()
    };
    let chosen_act = acts.clone();
    let menu = MenuButton {
        label: MenuLabel::More,
        items: Accessor::from(move || {
            (acts().iter())
                .map(|act| MenuItem {
                    label: act.named().to_string(),
                    key: Some(act.key().to_string()),
                    danger: matches!(act, Act::Terminate | Act::TerminateDerived),
                })
                .collect::<Vec<_>>()
        }),
        opens_on: Some(element),
        on_open: Some(Callback::new(move |()| {
            state.set_picked.set(Some(opened.clone()))
        })),
        starts_open: false,
        on_select: Callback::new(move |index: usize| {
            if let Some(act) = untrack(&chosen_act).get(index).copied() {
                run.run(act);
            }
        }),
        within: Some(within),
    };
    // Two lines, each there whatever the session is doing, so a row is as
    // tall whichever: its title, with what state it is in by an icon in
    // the place of its kind's (its program's, where its host gives one);
    // under it its kind, the state's word and its words. At the row's end its menu, and since when under it. A session
    // no pane shows has its title muted.
    let tone_of = move || this.with(|row| list::chip(&row.session).map(|_| tone(&row.session)));
    let word = move || this.with(|row| list::chip(&row.session).map(str::to_string));
    let terminal = move || this.with(|row| row.session.kind == "terminal");
    let given = move || {
        this.with(|row| (row.session.activity.as_ref()).and_then(|activity| activity.icon.clone()))
    };
    let lead = el("span").class(styles::LEAD).class(tone_of).children(
        Accessor::from(move || vec![(word(), terminal(), given())]).map_keyed(|item| {
            let (word, terminal, given) = &item.get();
            let given = given.as_ref().and_then(|svg| GivenIcon(svg.clone()).view());
            match (word.as_deref(), terminal, given) {
                (Some("working"), ..) => Icon::CircleNotch.view().class(styles::TURNING),
                (Some("failed"), ..) => Icon::XCircle.view(),
                (Some("unseen"), ..) => Icon::Circle.view(),
                (Some(_), ..) => Icon::Warning.view(),
                (None, _, Some(given)) => given,
                (None, true, None) => Icon::TerminalWindow.view(),
                (None, false, None) => Icon::Robot.view(),
            }
        }),
    );
    let title = el("span")
        .class(styles::TITLE)
        .class(move || (this.with(|row| !row.session.attached)).then_some(styles::AWAY))
        .text(said(|session| session.title.clone()));
    let time = el("span").class(styles::TIME).text(move || {
        let now = state.now.get();
        this.with(|row| {
            let activity = row.session.activity.as_ref()?;
            Some(list::ago(activity.since_ms, now))
        })
        .unwrap_or_default()
    });
    let said_under = move || {
        let kind = this.with(|row| Some(list::kind(&row.session).to_string()));
        let parts: Vec<String> = [kind, word(), detail()].into_iter().flatten().collect();
        parts.join(" · ")
    };
    let first = el("div").class(styles::LINE).child(lead).child(title);
    let second = el("div")
        .class(styles::LINE)
        .child(el("span").class(styles::LEAD))
        .child(el("span").class(styles::UNDER).text(said_under));
    let element = element
        .class(LIST_ROW)
        .class(styles::ROW)
        .class(move || {
            let chosen = is_chosen();
            (
                chosen.then_some(ROW_SELECTED),
                chosen.then_some(styles::SHOW_ACTIONS),
            )
        })
        .child(
            el("div")
                .class(styles::LABEL)
                .style("margin-left", move || {
                    let depth = this.with(|row| row.depth);
                    format!("{}px", 8 + depth * 16)
                })
                .child(first)
                .child(second),
        )
        .child(
            el("div")
                .class(styles::SIDE)
                .child(el("div").class(styles::ACTIONS).child(menu))
                .child(time),
        )
        .on("click", move |_| {
            state.set_picked.set(Some(picked.clone()));
            run.run(Act::GoTo);
        });
    // The chosen row is kept in view.
    effect(move |_| {
        if kept() {
            element.scroll_into_view();
        }
    });
    element
}

/// The session the workspace's cursor is on in `at`, or else the one the
/// focus is on: what the list's cursor follows. None where the cursor is
/// on no session, or the focus is on none.
fn followed(at: &workspace::State) -> Option<String> {
    match &at.cursor {
        Some(CursorTarget::Session(id)) => Some(id.clone()),
        Some(CursorTarget::Pane | CursorTarget::Strip) => None,
        None => at.focus.clone(),
    }
}

/// The chosen row, and what follows the workspace to move it: the one
/// picked while the list shows it, and where it has gone, what took its
/// place. Rows that change while the list does not have the keys are the
/// workspace's to choose among, where it is on one of them: where it is is
/// of the same moment as the rows (`workspace::State`).
///
/// Where the workspace is, and whether the list has the keys, are read when
/// the rows change, not followed: where only the workspace moves, `follow`
/// moves the choice.
fn choice(
    at: Accessor<workspace::State>,
    order: Accessor<Vec<Row>>,
    picked: Accessor<Option<String>>,
    set_picked: Setter<Option<String>>,
    has_keys: Accessor<bool>,
) -> Accessor<Option<String>> {
    // The choice, with the sessions it was made among.
    let choice = memo(move |before: Option<&(Option<String>, Vec<String>)>| {
        let rows: Vec<String> =
            order.with(|order| order.iter().map(|row| row.session.id.clone()).collect());
        let mut wanted = picked.get();
        let changed = before.is_none_or(|(_, was)| *was != rows);
        if changed
            && !has_keys.get_untracked()
            && let Some(followed) =
                (at.with_untracked(followed)).filter(|followed| rows.contains(followed))
        {
            wanted = Some(followed);
        }
        let chosen = match wanted {
            Some(wanted) if rows.contains(&wanted) => Some(wanted),
            wanted => {
                let was = (before.zip(wanted)).and_then(|((_, was), wanted)| {
                    was.iter().position(|session| *session == wanted)
                });
                rows.get(was.unwrap_or(0).min(rows.len().saturating_sub(1)))
                    .cloned()
            }
        };
        (chosen, rows)
    });
    let chosen = memo(move |_| choice.with(|(chosen, _)| chosen.clone()));
    // The cursor follows the workspace's cursor and focus to a session the
    // list shows, but while the focus is in the list: its own cursor is the
    // one shown then, and what the workspace says of it may be behind it.
    // (In workspace mode the keys are the shell's, not the list's.)
    // The focus is looked at after each layout, so the list follows again
    // once it has left the list too.
    let follow = move || {
        let Some(followed) = at.with_untracked(followed) else {
            return;
        };
        let shown =
            order.with_untracked(|order| order.iter().any(|row| row.session.id == followed));
        if shown && chosen.get_untracked().as_ref() != Some(&followed) {
            set_picked.set(Some(followed));
        }
    };
    effect(move |_| {
        at.track();
        if !has_keys.get_untracked() {
            follow();
        }
    });
    // The keys gone, the list follows the workspace again.
    when_keys_leave(has_keys, follow);
    chosen
}

/// Does an act.
fn run(state: State, order: Accessor<Vec<Row>>, gone: Callback<()>) -> Run {
    Callback::new(move |act| match act {
        Act::GoTo => {
            if let Some(session) = state.chosen_session() {
                control::show(&session.id);
                gone.run(());
            }
        }
        Act::Terminal => {
            if let Some(session) = state.chosen_session() {
                control::open_terminal(&session.id);
                gone.run(());
            }
        }
        Act::Terminate => ask(state, false),
        Act::TerminateDerived => ask(state, true),
        Act::NextWaiting => step(order, state, 0, true),
        Act::Search => state.set_searching.set(true),
    })
}

/// Asks whether to end the chosen session, and those derived from it where
/// `derived` and there are some.
fn ask(state: State, derived: bool) {
    let Some(session) = state.chosen_session() else {
        return;
    };
    let count = state.derived_from(&session.id);
    state.set_asked.set(Some(Asked {
        derived: (derived && count > 0).then_some(count),
        title: session.title,
        session: session.id,
    }));
}

/// Answers what was asked: the session ended, or kept.
fn answer(state: State, end: bool) {
    if let Some(asked) = state.asked.get_untracked()
        && end
    {
        match asked.derived {
            Some(_) => control::terminate_with_derived(&asked.session),
            None => control::terminate(&asked.session),
        }
    }
    state.set_asked.set(None);
}

/// Steps the choice `by` rows, or to the next that waits, round the list.
fn step(order: Accessor<Vec<Row>>, state: State, by: isize, waiting: bool) {
    let rows = order.get_untracked();
    let Some(at) = (state.chosen.get_untracked())
        .and_then(|chosen| rows.iter().position(|row| row.session.id == chosen))
    else {
        return;
    };
    let count = rows.len() as isize;
    // The next that waits is looked for round the list; a step stops
    // at its ends.
    let next = match waiting {
        true => (1..=count)
            .map(|step| (at as isize + step).rem_euclid(count) as usize)
            .find(|at| list::waits(&rows[*at].session)),
        false => Some((at as isize + by).clamp(0, count - 1) as usize),
    };
    if let Some(next) = next {
        state.set_picked.set(Some(rows[next].session.id.clone()));
    }
}

/// The search's field: what a search is typed into, and the keys that leave
/// it. The list, `root`, has the keys again once it is left.
fn search_field(state: State, root: El, takes_back: bool) -> El {
    let input = el("input")
        .attr("type", "text")
        .attr("placeholder", "Search")
        .keys(vec![
            Key::new("enter", "done", move || {
                state.set_searching.set(false);
                root.focus();
            }),
            Key::when(
                "esc",
                if takes_back { "clear" } else { "close" },
                move || {
                    if takes_back {
                        state.set_query.set(String::new());
                        state.set_searching.set(false);
                        root.focus();
                    }
                    takes_back
                },
            ),
        ])
        .on("input", move |event| {
            if let DomEventData::Input(input) = &event.data {
                state.set_query.set(input.value.clone());
            }
        })
        .set_value(&state.query.get_untracked());
    el("div")
        .class(styles::SEARCH)
        .child(match state.searching.get_untracked() {
            true => input.focus(),
            false => input,
        })
}

/// Asks whether to end a session over the whole workspace, as a pane shows
/// the list: a question is a dialog of its own, and the keys come back to
/// the list once it is answered.
fn asking_over_the_workspace(state: State) {
    let opened: Rc<RefCell<Option<Asked>>> = Rc::default();
    effect(move |_| {
        let Some(asked) = state.asked.get() else {
            *opened.borrow_mut() = None;
            return;
        };
        if opened.borrow().as_ref() == Some(&asked) {
            return;
        }
        *opened.borrow_mut() = Some(asked.clone());
        modal(move |close| {
            // (Taken away without an answer -- a press outside it -- it is
            // as if it were kept.)
            let left = asked.clone();
            on_cleanup(move || {
                if state.asked.get_untracked().as_ref() == Some(&left) {
                    state.set_asked.set(None);
                }
            });
            asked.dialog(Callback::new(move |end| {
                answer(state, end);
                close.close();
            }))
        });
    });
}

/// The list's keys, in the order they are wanted.
fn keys(state: State, run: Run, order: Accessor<Vec<Row>>, takes_back: bool) -> Vec<Key> {
    let mut keys = vec![
        Key::group("j/k", "move")
            .bind("j", move || step(order, state, 1, false))
            .bind("down", move || step(order, state, 1, false))
            .bind("k", move || step(order, state, -1, false))
            .bind("up", move || step(order, state, -1, false)),
    ];
    for (spelled, chord, label, act) in [
        ("enter", "enter", "go to", Act::GoTo),
        ("t", "t", "terminal", Act::Terminal),
        ("x", "x", "terminate", Act::Terminate),
        ("X", "shift+x", "with derived", Act::TerminateDerived),
        ("n", "n", "next waiting", Act::NextWaiting),
        ("/", "/", "search", Act::Search),
    ] {
        keys.push(Key::group(spelled, label).bind(chord, move || run.run(act)));
    }
    // A search that stands is taken back. (Over the workspace, Escape is
    // the sheet's, which leaves the list.)
    keys.push(match takes_back {
        true => Key::when("esc", "clear the search", move || {
            !state.query.get_untracked().is_empty() && {
                state.set_query.set(String::new());
                true
            }
        }),
        false => Key::when("esc", "close", || false),
    });
    keys
}

/// Asks whether to end a session over the list itself, where the list is
/// over the workspace: the dialog in it, and the list has the keys again
/// once it is answered.
fn asked_over_the_list(state: State, root: El, over_the_workspace: bool) -> Accessor<Vec<El>> {
    let asking = move || {
        (state.asked.get().into_iter())
            .filter(|_| !over_the_workspace)
            .collect::<Vec<_>>()
    };
    Accessor::from(asking).map_keyed(move |asked: Accessor<Asked>| {
        let asked = asked.get();
        let dialog = asked.dialog(Callback::new(move |end| {
            answer(state, end);
            root.focus();
        }));
        Dialog {
            content: dialog,
            on_dismiss: Callback::new(move |()| {
                answer(state, false);
                root.focus();
            }),
        }
        .view()
    })
}

fn list(shown: Shown) -> El {
    let workspace = guest::state(workspace::workspace());
    let sessions = memo(move |_| workspace.with(|at| at.sessions.clone()));
    let (query, set_query) = signal(String::new());
    let (searching, set_searching) = signal(false);
    let (picked, set_picked) = signal(workspace.with_untracked(followed));
    let (asked, set_asked) = signal(None);
    let (pressed, set_pressed) = signal(now_ms());
    let now = memo(move |_| {
        sessions.track();
        pressed.track();
        now_ms()
    });
    let groups = memo(move |_| sessions.with(|sessions| list::groups(sessions, &query.get())));
    let order: Accessor<Vec<Row>> = memo(move |_| {
        groups.with(|groups| groups.iter().flat_map(|group| group.rows.clone()).collect())
    });
    let root = el("div").class(styles::SESSIONS).attr("tabindex", "0");
    // Whether the list has the keys.
    let has_keys = root.has_focus_within();
    let state = State {
        sessions,
        query,
        set_query,
        searching,
        set_searching,
        set_picked,
        chosen: choice(workspace, order, picked, set_picked, has_keys),
        asked,
        set_asked,
        now,
        set_pressed,
    };

    let run = run(state, order, shown.gone);

    let scrolled = el("div").class(styles::ROWS);
    let list = scrolled.children(groups.map_keyed(move |group: Accessor<Group>| {
        el("div")
            .child(
                el("div")
                    .class(styles::BAND)
                    .child(el("span").text(move || group.with(|group| group.name.clone())))
                    .child(
                        el("span").text(move || group.with(|group| group.rows.len()).to_string()),
                    ),
            )
            .children(
                Accessor::from(move || group.with(|group| group.rows.clone()))
                    .map_keyed(move |row| self::row(state, row, run, scrolled)),
            )
    }));
    let list = list.when(
        move || groups.with(Vec::is_empty),
        move || {
            el("div")
                .class(styles::NONE)
                .text(move || match state.query.get().trim().is_empty() {
                    true => "No sessions".to_string(),
                    false => "No session is found".to_string(),
                })
        },
    );
    // Where the chosen session is, the workspace shows as workspace mode
    // does, while the focus is in the list.
    effect(move |_| guest::set_cursor(root, state.chosen.get().as_deref()));
    let takes_back = shown.escape_takes_a_search_back;

    // Asked whether to end a session: over the whole workspace, or over
    // the list. The keys come back to the list once it is answered.
    let over_the_workspace = shown.asks_over_the_workspace;
    if over_the_workspace {
        asking_over_the_workspace(state);
    }

    let root = root
        .when(
            move || state.searching.get() || !state.query.get().is_empty(),
            move || search_field(state, root, takes_back),
        )
        .child(list)
        .children(asked_over_the_list(state, root, over_the_workspace));

    // Any key reads the clock again, for what is said of when.
    root.keys(keys(state, run, order, takes_back))
        .on("keydown", move |_| state.set_pressed.set(now_ms()));
    root.focus()
}

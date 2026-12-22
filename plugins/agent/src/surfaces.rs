//! The surfaces an agent showed in its session (`docs/a2ui-design.md`): as
//! each is now, its data with what a person put in it, wherever it is
//! drawn. They are made of the calls in the session's record, so a session
//! resumed has them again, as its agent left them.
//!
//! An update is of the surface of its name shown last. One shown again
//! under a name takes the place of the one before, which is left only as a
//! line.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use horizon_a2ui::action::{self, Pressed};
use horizon_a2ui::evaluate::Scope;
use horizon_a2ui::pointer;
use horizon_a2ui::surface::{Place, Show, Update};
use horizon_a2ui::tools::{self, Called};
use horizon_a2ui::view::{Does, Making, Press, Surface as Drawn, Written};
use horizon_components::{Button, ButtonSize, Notice, NoticeTone};
use horizon_session_model::agent_display::{chrome, local};
use horizon_session_model::agent_model::{
    AgentFrameItem, AgentModel, MessageRole, SessionPhase, ToolCallStatus, now_ms,
};
use horizon_ui::{Accessor, Callback, Component, El, Owner, Setter, el, signal};
use serde_json::Value;

use crate::client::Session;

mod styles {
    horizon_ui::css_module! {"
        .shown { display: flex; flex-direction: column; gap: var(--u8);
                 padding: var(--u12); border: var(--line) solid var(--border);
                 border-radius: var(--radius); background: var(--background); }
        .head { display: flex; align-items: center; gap: var(--u8);
                font-size: var(--meta-size); line-height: var(--meta-line);
                color: var(--text-muted); }
        .name { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis;
                white-space: nowrap; }
        .pane { height: 100%; box-sizing: border-box; overflow-y: scroll; outline: none;
                padding: var(--u16); background: var(--background); color: var(--text);
                font-family: var(--font-family); font-size: var(--body-size);
                line-height: var(--body-line); }
        .over { display: flex; flex-direction: column; box-sizing: border-box;
                width: 640px; max-width: 90vw; max-height: calc(100vh - 160px);
                overflow-y: scroll; padding: var(--u16); outline: none;
                color: var(--text); font-family: var(--font-family);
                font-size: var(--body-size); line-height: var(--body-line); }
    "}
}

/// A surface as it is now.
pub struct Surface {
    /// The occurrence id of the call that showed it.
    call: String,
    /// What the agent knows it by.
    name: String,
    title: Option<String>,
    written: Accessor<Written>,
    set_written: Setter<Written>,
    data: Accessor<Arc<Value>>,
    set_data: Setter<Arc<Value>>,
    /// Another was shown under its name since.
    replaced: Accessor<bool>,
    set_replaced: Setter<bool>,
    /// The press the agent has not answered: the button's key, and when.
    sent: Accessor<Option<(String, u64)>>,
    set_sent: Setter<Option<(String, u64)>>,
}

impl Surface {
    fn new(call: String, show: Show) -> Self {
        let (written, set_written) = signal(Written {
            version: 0,
            components: show.components,
        });
        let (data, set_data) = signal(Arc::new(show.data));
        let (replaced, set_replaced) = signal(false);
        let (sent, set_sent) = signal(None);
        Self {
            call,
            name: show.surface,
            title: show.title,
            written,
            set_written,
            data,
            set_data,
            replaced,
            set_replaced,
            sent,
            set_sent,
        }
    }

    /// What it is called to a person.
    fn title(&self) -> &str {
        self.title.as_deref().unwrap_or(&self.name)
    }

    /// Changes it as the agent says. (What cannot be done of it, the
    /// agent was told by the server it called.)
    fn update(&self, update: &Update) {
        let mut data = (self.data.get_untracked()).as_ref().clone();
        let _ = update.change(&mut data);
        self.set_data.set(Arc::new(data));
        let was = self.written.get_untracked();
        if let Ok(components) = update.components_over(&was.components)
            && !Arc::ptr_eq(&components, &was.components)
        {
            self.set_written.set(Written {
                version: was.version + 1,
                components,
            });
        }
    }
}

/// A surface as a list on the page has it, told apart by its call.
#[derive(Clone)]
struct Listed(Rc<Surface>);

impl PartialEq for Listed {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl horizon_ui::Keyed for Listed {
    type Key = String;

    fn key(&self) -> String {
        self.0.call.clone()
    }
}

/// A session's surfaces, in the order shown.
pub struct Surfaces {
    all: Accessor<Vec<Listed>>,
    set_all: Setter<Vec<Listed>>,
    /// The calls taken in: one is, once it is over.
    taken: RefCell<Vec<String>>,
    /// Whether what comes is of now, and not of the record.
    following: Cell<bool>,
    /// The surface to be shown in a pane that has not been.
    aside: RefCell<Option<String>>,
    /// What the surfaces' signals, and the presses being sent, are made
    /// under: they go with the session.
    owner: Owner,
}

impl Surfaces {
    pub fn new() -> Self {
        let owner = Owner::new();
        let (all, set_all) = owner.with(|| signal(Vec::new()));
        Self {
            all,
            set_all,
            taken: RefCell::default(),
            following: Cell::new(false),
            aside: RefCell::default(),
            owner,
        }
    }

    /// The session's record has been told: what comes from here on is
    /// what its agent does now.
    pub fn follow(&self) {
        self.following.set(true);
    }

    /// Takes in what the call `call` did, where it is over and is one of
    /// these tools'.
    pub fn called(&self, call: &str, model: &AgentModel) {
        let found = (model.frame.items.iter().rev()).find_map(|item| match item {
            AgentFrameItem::ToolCall(found) if found.occurrence_id == call => Some(found),
            _ => None,
        });
        let Some(found) = found.filter(|found| found.status == ToolCallStatus::Completed) else {
            return;
        };
        if self.taken.borrow().iter().any(|taken| taken == call) {
            return;
        }
        let Some(did) = tools::called(&found.tool_id, &found.input) else {
            return;
        };
        self.taken.borrow_mut().push(call.to_string());
        match did {
            Called::Show(show) => {
                if let Some(before) = self.named(&show.surface) {
                    before.set_replaced.set(true);
                }
                if show.place == Place::Pane && self.following.get() {
                    *self.aside.borrow_mut() = Some(show.surface.clone());
                }
                let shown = self.owner.with(|| Surface::new(call.to_string(), show));
                self.set_all.update(|all| all.push(Listed(Rc::new(shown))));
            }
            Called::Update(update) => {
                if let Some(surface) = self.named(&update.surface) {
                    surface.update(&update);
                }
            }
        }
    }

    /// Takes in that the agent rests: a press its record holds is
    /// answered, and its surface can be pressed again.
    pub fn rested(&self, model: &AgentModel) {
        if (model.frame.phase).is_some_and(SessionPhase::indicates_turn_in_flight) {
            return;
        }
        for Listed(surface) in self.all.get_untracked() {
            let Some((_, at_ms)) = surface.sent.get_untracked() else {
                continue;
            };
            let is_held = model.frame.items.iter().any(|item| {
                matches!(item, AgentFrameItem::Message(message)
                    if message.role == MessageRole::User
                        && action::is_of(&message.text, &surface.name, at_ms))
            });
            if is_held {
                surface.set_sent.set(None);
            }
        }
    }

    /// The surface to be shown in a pane beside the session's, once.
    pub fn take_aside(&self) -> Option<String> {
        self.aside.borrow_mut().take()
    }

    /// The surface shown last under `name`.
    fn named(&self, name: &str) -> Option<Rc<Surface>> {
        self.all.with_untracked(|all| {
            (all.iter().rev())
                .find(|Listed(surface)| surface.name == name)
                .map(|Listed(surface)| surface.clone())
        })
    }

    /// The name of the surface shown last.
    pub fn last(&self) -> Option<String> {
        (self.all).with_untracked(|all| all.last().map(|Listed(surface)| surface.name.clone()))
    }
}

/// Sends a press of `surface` to its session's agent, as the person's
/// message.
fn press(session: &Rc<Session>, surface: &Rc<Surface>, press: Press) {
    if surface.sent.with_untracked(Option::is_some) {
        return;
    }
    let pressed = Pressed {
        surface: surface.name.clone(),
        title: surface.title().to_string(),
        component: press.component,
        label: press.label,
        at_ms: now_ms(),
    };
    let data = surface.data.get_untracked();
    let scope = Scope {
        data: &data,
        path: &press.path,
        index: press.index,
    };
    let message = match action::message(&pressed, &press.event, &scope) {
        Ok(message) => message,
        Err(why) => return session.notice(format!("“{}” was not sent: {why}", pressed.label)),
    };
    surface.set_sent.set(Some((press.key, pressed.at_ms)));
    let (sending, surface) = (session.clone(), surface.clone());
    // (The session's work: the view pressed in may be gone before it is
    // over.)
    session.surfaces.owner.with(|| {
        horizon_ui::guest::spawn(async move {
            // (What refused it is said in the session.)
            if sending.prompted(message, Vec::new()).await.is_err() {
                surface.set_sent.set(None);
                horizon_ui::relayout();
            }
        });
    });
}

/// The surface itself, as `session` has it.
fn drawn(session: &Rc<Session>, surface: &Rc<Surface>) -> El {
    let (changed, pressed, pressing) = (surface.clone(), surface.clone(), session.clone());
    let sent = surface.sent;
    let directory = session.directory.borrow().clone();
    let (opening, linking) = (directory.clone(), directory.clone());
    Drawn {
        written: surface.written,
        data: surface.data,
        write: Callback::new(move |(path, value): (String, Value)| {
            let mut data = (changed.data.get_untracked()).as_ref().clone();
            if pointer::set(&mut data, &path, value).is_ok() {
                changed.set_data.set(Arc::new(data));
            }
        }),
        sent: Accessor::from(move || sent.with(|sent| sent.as_ref().map(|(key, _)| key.clone()))),
        does: Does {
            press: Callback::new(move |made| press(&pressing, &pressed, made)),
            open_url: Callback::new(move |target: String| {
                match local::path(&target, linking.as_deref()) {
                    Some(path) => horizon_ui::guest::open_file(&path),
                    None => horizon_ui::guest::open_url(&target),
                }
            }),
            open_file: Callback::new(move |path: String| {
                if let Some(path) = local::path(&path, opening.as_deref()) {
                    horizon_ui::guest::open_file(&path);
                }
            }),
            image: Callback::new(move |target: String| image(&target, directory.as_deref())),
            over: Callback::new(|making: Making| {
                horizon_ui::guest::modal(move |_| {
                    el("div")
                        .class(styles::OVER)
                        .attr("tabindex", "0")
                        .child(making())
                        .focus()
                });
            }),
        },
    }
    .view()
}

/// The image `target` names, where it is one a view draws without asking
/// anyone: held in the target itself, or in a file under the session's
/// directory. (As the agent's Markdown's are: `view/turn.rs`.)
fn image(target: &str, directory: Option<&str>) -> Option<El> {
    if target.starts_with("data:") {
        let (kind, _) = target.split_once([';', ','])?;
        return local::is_image_type(kind.strip_prefix("data:")?)
            .then(|| el("img").attr("src", target.to_string()));
    }
    let path = local::path(target, directory).filter(|path| local::is_image(path))?;
    directory
        .is_some_and(|directory| local::within(&path, directory))
        .then(|| el("img").attr("src", local::url(&path)))
}

fn line(text: impl Into<String>) -> El {
    Notice {
        tone: NoticeTone::Muted,
        text: Accessor::value(text.into()),
    }
    .view()
}

/// The surface the call `call` showed, where it is in the conversation.
pub fn in_conversation(session: &Rc<Session>, call: &str) -> El {
    let found = session.surfaces.all.with_untracked(|all| {
        (all.iter())
            .find(|Listed(surface)| surface.call == call)
            .map(|Listed(surface)| surface.clone())
    });
    let Some(surface) = found else {
        return el("div");
    };
    let (session, replaced) = (session.clone(), surface.replaced);
    el("div").children(
        Accessor::from(move || vec![replaced.get()]).map_keyed(move |replaced| {
            if replaced.get_untracked() {
                return line(chrome::surface_replaced(surface.title()));
            }
            let (id, name) = (session.id.clone(), surface.name.clone());
            let head = el("div")
                .class(styles::HEAD)
                .child(
                    el("span")
                        .class(styles::NAME)
                        .text(surface.title().to_string()),
                )
                .child(Button {
                    label: chrome::OPEN_IN_PANE.into(),
                    size: ButtonSize::Small,
                    on_press: Some(Callback::new(move |()| open_beside(&id, &name))),
                    ..Default::default()
                });
            el("div")
                .class(styles::SHOWN)
                .child(head)
                .child(drawn(&session, &surface))
        }),
    )
}

/// Shows the surface `name` of the session `id` in a pane beside the view
/// this is the work of, with the keys.
pub fn open_beside(id: &str, name: &str) {
    horizon_ui::guest::show(&state(id, name), horizon_ui::guest::Place::Beside);
}

/// Shows the surface `name` of the session `id` beside the session's own
/// view, where that is shown, the keys staying where they are.
pub fn open_aside(id: &str, name: &str) {
    horizon_ui::guest::show(&state(id, name), horizon_ui::guest::Place::Aside);
}

fn state(id: &str, name: &str) -> crate::agent::surface::State {
    crate::agent::surface::State {
        session: id.to_string(),
        surface: name.to_string(),
    }
}

/// A pane's view of the surface `name` of the session the workspace knows
/// as `id`: the one shown last under that name.
pub fn pane(id: String, name: String) -> El {
    use crate::agent::Held;

    /// The session, as far as it is known.
    #[derive(Clone)]
    enum Known {
        Waiting,
        Refused(String),
        Held(Rc<Held>),
    }
    let (known, set_known) = signal((0u64, Known::Waiting));
    horizon_ui::guest::spawn(async move {
        let now = match Held::resume(id).await {
            Ok(held) => Known::Held(Rc::new(held)),
            Err(why) => Known::Refused(why),
        };
        set_known.set((1, now));
        horizon_ui::relayout();
    });
    let (called, shown) = (name.clone(), name.clone());
    let title = move || {
        let session = known.with(|(_, known)| match known {
            Known::Held(held) => Some(held.session().clone()),
            _ => None,
        });
        let last = session.and_then(|session| {
            session.surfaces.all.with(|all| {
                (all.iter().rev())
                    .find(|Listed(surface)| surface.name == called)
                    .map(|Listed(surface)| surface.title().to_string())
            })
        });
        last.unwrap_or_else(|| called.clone())
    };
    let body =
        Accessor::from(move || vec![known.with(|(version, _)| *version)]).map_keyed(move |_| {
            match known.with_untracked(|(_, known)| known.clone()) {
                Known::Waiting => line(chrome::SURFACE_WAITING),
                Known::Refused(why) => Notice {
                    tone: NoticeTone::Danger,
                    text: Accessor::value(why),
                }
                .view(),
                Known::Held(held) => {
                    let (all, name) = (held.session().surfaces.all, shown.clone());
                    let last = Accessor::from(move || {
                        all.with(|all| {
                            let last = all.iter().rev().find(|Listed(one)| one.name == name);
                            last.cloned().into_iter().collect::<Vec<_>>()
                        })
                    });
                    let session = held.session().clone();
                    let missing = move || last.with(Vec::is_empty);
                    el("div")
                        .when(missing, || line(chrome::SURFACE_MISSING))
                        .children(last.map_keyed(move |listed| {
                            let Listed(surface) = listed.get_untracked();
                            drawn(&session, &surface)
                        }))
                }
            }
        });
    el("div")
        .class(styles::PANE)
        .attr("tabindex", "0")
        .attr("data-title", title)
        .children(body)
}

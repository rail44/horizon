//! A pane's session: held through this extension's own interface
//! (`horizon-ext:agent/sessions`, another instance of this extension being
//! its client), what it sends folded, and the view (`view.rs`) given what
//! the fold adapts to. What the view asks goes to the session.

use std::cell::RefCell;
use std::rc::Rc;

use agent_client_protocol_schema::v2;
use horizon_session_model::agent_display::{Stoppable, Unit};
use horizon_session_model::agent_model::{
    AgentEvent, AgentModel, EffortSelection, ModelChoices, OtherOption, Permission,
    PermissionDecision, ToolCallIdentity, now_ms,
};
use horizon_session_model::agent_view::adapter::{SettledUnits, adapt};
use horizon_ui::signal;
use horizon_ui::{Accessor, Callback};
use serde_json::Value;

use crate::agent::Held;
use crate::agent::exports::horizon_ext::agent::sessions::GuestSession;
use crate::client::Carried;
use crate::view::{AgentView, Asked, Attached, Files};

/// What the prompt `attached` is sent with: each file under `directory`,
/// the one the files were listed from.
pub fn carried(attached: Vec<Attached>, directory: &str) -> Vec<Carried> {
    (attached.into_iter())
        .map(|attached| match attached {
            Attached::File(path) => Carried::File {
                directory: directory.to_string(),
                path,
            },
            Attached::Image { mime_type, url } => Carried::Image {
                mime_type,
                // (What follows the `data:` URL's comma.)
                data: url.split_once(',').map_or("", |(_, data)| data).to_string(),
            },
        })
        .collect()
}

/// The session a pane shows, once it is held: what its commands and its
/// model picker reach it by.
#[derive(Clone)]
pub struct Showing {
    pub session: Rc<RefCell<Option<Rc<Held>>>>,
    /// The session as folded so far, for a command to read as it is
    /// carried out.
    pub model: Rc<RefCell<AgentModel>>,
    /// The models and the reasoning effort the session offers, as they
    /// change.
    pub choices: Accessor<Choices>,
    /// The session's other options, as they change.
    pub options: Accessor<Vec<OtherOption>>,
    /// Sets one of its options, by the option's id: what the pickers do
    /// with a pick.
    pub set: Rc<dyn Fn(String, Chosen)>,
}

/// What an option is set to.
pub enum Chosen {
    /// One of a select's entries, by its value.
    Value(String),
    /// A boolean, on or off.
    Switch(bool),
}

/// What a session offers to choose among: its models and its reasoning
/// effort, where it has one.
pub type Choices = (ModelChoices, Option<EffortSelection>);

/// An event of the fold from one message of the session's log.
pub fn event_of(message: &str, own: &v2::SessionId) -> Option<AgentEvent> {
    let message: Value = serde_json::from_str(message).ok()?;
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    match message.get("method")?.as_str()? {
        "session/update" => {
            let update = serde_json::from_value(params.get("update")?.clone()).ok()?;
            Some(AgentEvent::Update(Box::new(update)))
        }
        "session/request_permission" => {
            let request: v2::RequestPermissionRequest = serde_json::from_value(params).ok()?;
            let id = message.get("id").cloned().unwrap_or(Value::Null);
            let permission = Permission::from_request(&request, own, &id)?;
            Some(AgentEvent::PermissionRequested(
                permission,
                Box::new(request),
            ))
        }
        "horizon/permission-resolved" => {
            let occurrence_id = params.get("toolCallId")?.as_str()?.to_string();
            let decision: PermissionDecision =
                serde_json::from_value(params.get("decision")?.clone()).ok()?;
            Some(AgentEvent::PermissionResolved {
                identity: ToolCallIdentity { occurrence_id },
                decision,
            })
        }
        "horizon/ended" => Some(AgentEvent::Ended),
        "horizon/cancel-sent" => Some(AgentEvent::CancelSent),
        _ => None,
    }
}

/// The pane's state for the session the agent names `id`, which follows
/// it once it is held: the view of it, given that, and what reaches the
/// session.
pub fn live(id: String) -> (AgentView, Showing) {
    let session: Rc<RefCell<Option<Rc<Held>>>> = Rc::default();
    let approvals: Rc<RefCell<Vec<(String, ToolCallIdentity)>>> = Rc::default();
    let model = Rc::new(RefCell::new(AgentModel::of_session(id.clone())));
    let (shown, set_shown) = signal(None);
    let (choices, set_choices) = signal(Choices::default());
    let (options, set_options) = signal(Vec::<OtherOption>::new());
    let setting = session.clone();
    let showing = Showing {
        session: session.clone(),
        model: model.clone(),
        choices,
        options,
        // (The session says so itself when it has changed.)
        set: Rc::new(move |option, chosen| {
            let Some(held) = setting.borrow().clone() else {
                return;
            };
            horizon_ui::guest::spawn(async move {
                let _ = match chosen {
                    Chosen::Value(value) => held.set_option(option, value).await,
                    Chosen::Switch(on) => held.set_switch(option, on).await,
                };
            });
        }),
    };
    let picking = showing.clone();
    let (files, set_files) = signal(Files::default());
    let (takes_images, set_takes_images) = signal(false);
    let (directory, set_directory) = signal(None::<String>);
    // The directory the files were listed from last.
    let listed_from: Rc<RefCell<String>> = Rc::default();
    let (from, listed) = (listed_from.clone(), id.clone());
    let (asking, known) = (session.clone(), approvals.clone());
    let ask = Callback::new(move |asked: Asked| {
        let held = asking.borrow();
        let Some(session) = held.as_ref() else {
            return;
        };
        let identity = |id: &str| {
            (known.borrow().iter())
                .find(|(known, _)| known == id)
                .map(|(_, identity)| identity.occurrence_id.clone())
        };
        match asked {
            Asked::Send(text, attached) => {
                let directory = from.borrow().clone();
                session
                    .session()
                    .prompt_with(text, carried(attached, &directory));
            }
            Asked::ListFiles => list_files(listed.clone(), from.clone(), set_files),
            Asked::Approve(id) => {
                if let Some(identity) = identity(&id) {
                    session.approve(identity);
                }
            }
            Asked::Deny(id) => {
                if let Some(identity) = identity(&id) {
                    session.deny(identity, None);
                }
            }
            Asked::Choose(id, option) => {
                if let Some(identity) = identity(&id) {
                    session.choose(identity, option);
                }
            }
            Asked::Stop => session.cancel(),
            Asked::StopBackground(Stoppable::Terminal(terminal)) => {
                session.cancel_terminal(terminal)
            }
            Asked::StopBackground(Stoppable::Subagent(child)) => session.cancel_child(child),
            Asked::SwitchModel => crate::picker::open(&picking, crate::picker::Start::Providers),
            // (It is started: nothing of before is opened in its place.)
            Asked::OpenPast => {}
        }
    });
    let surfaces = session.clone();
    let surface = Callback::new(move |call: String| match surfaces.borrow().as_ref() {
        Some(held) => crate::surfaces::in_conversation(held.session(), &call),
        None => horizon_ui::el("div"),
    });
    // (What a task shows is the work of this view's only under its owner.)
    let owner = horizon_ui::Owner::current();
    horizon_ui::guest::spawn(async move {
        let held =
            match Held::resume(id.clone()).await {
                Ok(held) => held,
                Err(error) => {
                    let notice = v2::Notice::new(v2::NoticeSeverity::Error, error);
                    model.borrow_mut().apply(AgentEvent::Update(Box::new(
                        v2::SessionUpdate::Notice(notice),
                    )));
                    let adapted = adapt(
                        &model.borrow(),
                        true,
                        now_ms(),
                        &mut SettledUnits::default(),
                    );
                    set_shown.set(Some(adapted.transcript));
                    horizon_ui::relayout();
                    return;
                }
            };
        let own = v2::SessionId::new(id.clone());
        let read = held.session().clone();
        set_takes_images.set(read.takes_images());
        set_directory.set(read.directory.borrow().clone());
        *session.borrow_mut() = Some(Rc::new(held));
        // (Read as the session itself: a stream of this extension's own
        // would be written and read in one instance, which wasmtime does
        // not do for strings.)
        // (What was to be shown beside the session while no pane showed it
        // is not, now.)
        let _ = read.surfaces.take_aside();
        let mut seen = 0;
        let mut settled = SettledUnits::default();
        // The units last handed to the view.
        let mut kept: Vec<Rc<Unit>> = Vec::new();
        loop {
            if session.borrow().is_none() {
                return;
            }
            let now = read.changes.now();
            let (messages, count) = read.messages_since(seen);
            seen = count;
            if !messages.is_empty() {
                let mut folded = model.borrow_mut();
                for message in &messages {
                    if let Some(event) = event_of(message, &own) {
                        folded.apply(event);
                    }
                }
                let adapted = adapt(&folded, false, now_ms(), &mut settled);
                let offered = (folded.models.clone(), folded.effort.clone());
                let others = folded.options.clone();
                drop(folded);
                if choices.with_untracked(|was| *was != offered) {
                    set_choices.set(offered);
                }
                if options.with_untracked(|was| *was != others) {
                    set_options.set(others);
                }
                let mut pending: Vec<(String, ToolCallIdentity)> =
                    adapted.approvals.into_iter().collect();
                pending.sort_by(|a, b| a.0.cmp(&b.0));
                *approvals.borrow_mut() = pending;
                let mut transcript = adapted.transcript;
                transcript.units = keep_units(&kept, transcript.units);
                kept = transcript.units.clone();
                set_shown.set(Some(transcript));
                horizon_ui::relayout();
            }
            if let (Some(name), Some(owner)) = (read.surfaces.take_aside(), &owner) {
                owner.with(|| crate::surfaces::open_aside(&read.id, &name));
            }
            read.changes.past(now).await;
        }
    });
    let view = AgentView {
        shown,
        ask,
        files,
        takes_images,
        directory,
        surface,
        unstarted: false,
    };
    (view, showing)
}

/// Lists the files of the session `id` into `files` as they come, from
/// the directory told in `from`: those found so far each time they have
/// doubled, and all of them at the end.
pub fn list_files(id: String, from: Rc<RefCell<String>>, files: horizon_ui::Setter<Files>) {
    use horizon_ui::guest::finder;

    horizon_ui::guest::spawn(async move {
        let listing = Files {
            listing: true,
            ..Files::default()
        };
        files.set(listing);
        let finder::Listing {
            directory,
            mut items,
        } = match finder::list_files(id).await {
            Ok(listing) => listing,
            Err(why) => {
                files.set(Files {
                    refused: Some(why),
                    ..Files::default()
                });
                return;
            }
        };
        *from.borrow_mut() = directory;
        let mut paths: Vec<String> = Vec::new();
        let mut told = 0;
        let tell = |paths: &Vec<String>, listing: bool| {
            files.set(Files {
                paths: Rc::new(paths.clone()),
                listing,
                refused: None,
            });
        };
        loop {
            let (_, read) = items.read(Vec::with_capacity(8)).await;
            // (A listing that ends without saying how: what came is kept.)
            let mut over = read.is_empty();
            for item in read {
                match item {
                    finder::ListingItem::Paths(found) => paths.extend(found),
                    finder::ListingItem::Finished(_) => over = true,
                }
            }
            if over {
                tell(&paths, false);
                return;
            }
            if paths.len() >= told * 2 {
                told = paths.len().max(1);
                tell(&paths, true);
            }
        }
    });
}

/// `units`, each one equal to the one in its place in `kept` being that
/// allocation: the view tells an unchanged unit by its pointer, and keeps
/// its elements.
fn keep_units(kept: &[Rc<Unit>], units: Vec<Rc<Unit>>) -> Vec<Rc<Unit>> {
    (units.into_iter().enumerate())
        .map(|(index, unit)| match kept.get(index) {
            Some(before) if Rc::ptr_eq(before, &unit) || *before == unit => before.clone(),
            _ => unit,
        })
        .collect()
}

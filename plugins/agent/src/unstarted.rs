//! A pane's session before it is started: the workspace made the pane,
//! and nothing is at the agent's end until its person asks something
//! here. The view (`view.rs`) is the one a session has, empty: its model
//! and its other options are those the agent says a session in the
//! directory would start with (ACP's `session/options`), chosen among
//! here and given to the session as it starts (`session/new`'s
//! `configOptions`). The first prompt starts it; a session of before, of
//! those at the root of the project the directory is in, can be opened in
//! its place (`past.rs`). Either way the workspace is told
//! which session the pane's is from then on (`session-control.begin`),
//! and makes the pane again as that session's.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use agent_client_protocol_schema::v2;
use horizon_session_model::agent_model::{AgentEvent, AgentModel, OtherOption};
use horizon_session_model::agent_view::adapter::{SettledUnits, adapt, unix_epoch_ms};
use horizon_ui::guest::bindings::horizon::ui::session_control as control;
use horizon_ui::{Callback, Setter, signal};

use crate::client::{self, Carried};
use crate::shown::{Choices, Chosen, Showing, list_files};
use crate::view::{AgentView, Asked, Attached, Files};

thread_local! {
    /// The agent each session not started is to be of, by the workspace's
    /// id of it: a pane made again asks for it no more.
    static AGENTS: RefCell<HashMap<String, String>> = RefCell::default();
}

/// A session not started, as its pane has it.
struct Unstarted {
    /// The workspace's id of it.
    was: String,
    directory: String,
    /// The project the directory is in: the sessions of before offered
    /// in its place are those that work at its root.
    project: String,
    /// The agent it is to be of, once that is known.
    agent: RefCell<Option<String>>,
    /// The options the agent says it would start with, as they are
    /// chosen among here.
    offered: RefCell<Vec<v2::SessionConfigOption>>,
    /// What was chosen, in the order chosen: what the session is given as
    /// it starts.
    chosen: RefCell<Vec<v2::InitialSessionConfigOption>>,
    /// Whether it is being started.
    starting: Cell<bool>,
    model: Rc<RefCell<AgentModel>>,
    set_shown: Setter<Option<horizon_session_model::agent_display::Transcript>>,
    set_choices: Setter<Choices>,
    set_options: Setter<Vec<OtherOption>>,
}

impl Unstarted {
    /// Takes in `update` as a session's own, and shows what comes of it.
    fn tell(&self, update: v2::SessionUpdate) {
        let mut model = self.model.borrow_mut();
        model.apply(AgentEvent::Update(Box::new(update)));
        let adapted = adapt(&model, false, unix_epoch_ms(), &mut SettledUnits::default());
        self.set_choices
            .set((model.models.clone(), model.effort.clone()));
        self.set_options.set(model.options.clone());
        drop(model);
        self.set_shown.set(Some(adapted.transcript));
        horizon_ui::relayout();
    }

    fn notice(&self, severity: v2::NoticeSeverity, message: String) {
        self.tell(v2::SessionUpdate::Notice(v2::Notice::new(
            severity, message,
        )));
    }

    /// Chooses `chosen` for the option `option`: shown as the option's
    /// value, and given to the session as it starts. (What else the
    /// agent would change with it -- the efforts another model takes --
    /// is the session's to say once it has started.)
    fn choose(&self, option: String, chosen: Chosen) {
        let value = match &chosen {
            Chosen::Value(value) => v2::SessionConfigOptionValue::id(value.clone()),
            Chosen::Switch(on) => v2::SessionConfigOptionValue::boolean(*on),
        };
        for offered in self.offered.borrow_mut().iter_mut() {
            if offered.config_id.0.as_ref() != option {
                continue;
            }
            match (&mut offered.kind, &chosen) {
                (v2::SessionConfigKind::Select(select), Chosen::Value(value)) => {
                    select.current_value = v2::SessionConfigValueId::new(value.clone());
                }
                (v2::SessionConfigKind::Boolean(boolean), Chosen::Switch(on)) => {
                    boolean.current_value = *on;
                }
                _ => {}
            }
        }
        let mut all = self.chosen.borrow_mut();
        all.retain(|was| was.config_id.0.as_ref() != option);
        all.push(v2::InitialSessionConfigOption::new(option, value));
        drop(all);
        let options = v2::ConfigOptionUpdate::new(self.offered.borrow().clone());
        self.tell(v2::SessionUpdate::ConfigOptionUpdate(options));
    }

    /// Tells the workspace the pane's session is `id` from here.
    fn begin(&self, id: &str) {
        AGENTS.with(|agents| agents.borrow_mut().remove(&self.was));
        control::begin(&self.was, id);
    }

    /// Starts the session with the prompt `text` and what it carries.
    async fn start(self: Rc<Self>, text: String, carried: Vec<Carried>) {
        let Some(agent) = self.agent.borrow().clone() else {
            return;
        };
        if self.starting.replace(true) {
            return;
        }
        let options = self.chosen.borrow().clone();
        let started = client::start(client::Start {
            agent: Some(agent),
            directory: self.directory.clone(),
            instructions: None,
            read_only_tools: false,
            options,
        })
        .await;
        match started {
            Ok(session) => {
                session.prompt_with(text, carried);
                self.begin(&session.id);
            }
            Err(error) => {
                self.starting.set(false);
                let message = format!("the session did not start: {error}");
                self.notice(v2::NoticeSeverity::Error, message);
            }
        }
    }

    /// Reads what a session of its agent would start with; the agent
    /// asked of its person first, where the pane is `fresh` and there is
    /// more than one. One asked for and not chosen ends the pane.
    async fn read(self: Rc<Self>, fresh: bool) {
        let known = AGENTS.with(|agents| agents.borrow().get(&self.was).cloned());
        let agent = match known {
            Some(agent) => agent,
            None => {
                let agents = crate::agents::agents();
                match fresh && agents.len() > 1 {
                    true => match crate::chooser::ask(agents).await {
                        Some(agent) => agent,
                        None => return control::terminate(&self.was),
                    },
                    false => crate::agents::default_agent(),
                }
            }
        };
        AGENTS.with(|agents| {
            (agents.borrow_mut()).insert(self.was.clone(), agent.clone());
        });
        *self.agent.borrow_mut() = Some(agent.clone());
        match client::offered(&agent, &self.directory).await {
            Ok(offered) => {
                *self.offered.borrow_mut() = offered.options.clone();
                let options = v2::ConfigOptionUpdate::new(offered.options);
                self.tell(v2::SessionUpdate::ConfigOptionUpdate(options));
                if !offered.commands.is_empty() {
                    let commands = v2::AvailableCommandsUpdate::new(offered.commands);
                    self.tell(v2::SessionUpdate::AvailableCommandsUpdate(commands));
                }
            }
            Err(error) => {
                let message = format!("the agent {agent} did not start: {error}");
                self.notice(v2::NoticeSeverity::Error, message);
            }
        }
    }
}

/// The pane's state for the session the workspace knows as `was`, not
/// started, to work in `directory`, of the project `project`: the view of
/// it, and what its commands and pickers reach.
pub fn view(was: String, directory: String, project: String, fresh: bool) -> (AgentView, Showing) {
    let model = Rc::new(RefCell::new(AgentModel::of_session(was.clone())));
    let (shown, set_shown) = signal(None);
    let (choices, set_choices) = signal(Choices::default());
    let (options, set_options) = signal(Vec::<OtherOption>::new());
    let (files, set_files) = signal(Files::default());
    let (takes_images, set_takes_images) = signal(false);
    let (shown_directory, _) = signal(Some(directory.clone()));
    let unstarted = Rc::new(Unstarted {
        was: was.clone(),
        directory,
        project,
        agent: RefCell::new(None),
        offered: RefCell::default(),
        chosen: RefCell::default(),
        starting: Cell::new(false),
        model: model.clone(),
        set_shown,
        set_choices,
        set_options,
    });
    let choosing = unstarted.clone();
    let showing = Showing {
        session: Rc::default(),
        model,
        choices,
        options,
        set: Rc::new(move |option, chosen| choosing.choose(option, chosen)),
    };
    let reading = unstarted.clone();
    horizon_ui::guest::spawn(async move {
        let read = reading.clone();
        read.read(fresh).await;
        if let Some(agent) = reading.agent.borrow().as_deref() {
            set_takes_images.set(client::takes_images(agent));
        }
    });
    // The directory the files were listed from last.
    let listed_from: Rc<RefCell<String>> = Rc::default();
    let (from, picking) = (listed_from.clone(), showing.clone());
    let ask = Callback::new(move |asked: Asked| match asked {
        Asked::Send(text, attached) => {
            let directory = from.borrow().clone();
            let carried = (attached.into_iter())
                .map(|attached| match attached {
                    Attached::File(path) => Carried::File {
                        directory: directory.clone(),
                        path,
                    },
                    Attached::Image { mime_type, url } => Carried::Image {
                        mime_type,
                        data: url.split_once(',').map_or("", |(_, data)| data).to_string(),
                    },
                })
                .collect();
            horizon_ui::guest::spawn(unstarted.clone().start(text, carried));
        }
        Asked::ListFiles => list_files(was.clone(), from.clone(), set_files),
        Asked::SwitchModel => crate::picker::open(&picking, false),
        Asked::OpenPast => {
            let unstarted = unstarted.clone();
            let Some(agent) = unstarted.agent.borrow().clone() else {
                return;
            };
            horizon_ui::guest::spawn(async move {
                match crate::past::ask(&agent, &unstarted.project).await {
                    Ok(Some(id)) => unstarted.begin(&id),
                    Ok(None) => {}
                    Err(error) => {
                        let message = format!("the sessions were not listed: {error}");
                        unstarted.notice(v2::NoticeSeverity::Error, message);
                    }
                }
            });
        }
        // (There is no turn to stop, and nothing asked to answer.)
        Asked::Approve(_)
        | Asked::Deny(_)
        | Asked::Choose(..)
        | Asked::Stop
        | Asked::StopBackground(_) => {}
    });
    let view = AgentView {
        shown,
        ask,
        files,
        takes_images,
        directory: shown_directory,
        unstarted: true,
    };
    (view, showing)
}

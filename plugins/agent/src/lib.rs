//! The agent's client and its view (`docs/agent-as-extension-design.md`,
//! board #114): speaks ACP to the agents' programs the shell starts
//! (`horizon:ui/agent-program`, `horizon:ui/process`), hosts the
//! workspace's agent sessions
//! (`horizon:ui/hosted-sessions`), and provides them to other extensions
//! and to its own view (`horizon-ext:agent/sessions`).
pub mod summary;

#[cfg(target_family = "wasm")]
mod agents;
#[cfg(target_family = "wasm")]
mod chooser;
#[cfg(target_family = "wasm")]
mod client;
#[cfg(target_family = "wasm")]
mod manage;
#[cfg(target_family = "wasm")]
mod modal;
#[cfg(target_family = "wasm")]
mod options;
#[cfg(target_family = "wasm")]
mod past;
#[cfg(target_family = "wasm")]
mod picker;
#[cfg(target_family = "wasm")]
mod registry;
#[cfg(target_family = "wasm")]
mod rpc;
#[cfg(target_family = "wasm")]
mod shown;
#[cfg(target_family = "wasm")]
mod surfaces;
#[cfg(target_family = "wasm")]
mod unstarted;
#[cfg(target_family = "wasm")]
mod view;
#[cfg(target_family = "wasm")]
mod wait;

#[cfg(target_family = "wasm")]
#[horizon_ui::plugin(
    name = "agent",
    title = "Agent",
    access(write = ["{data}/agent/registry"], fetch = ["*"], start = true),
    provides = ["sessions", "horizon:ui/hosted-sessions"]
)]
mod agent {
    /// An entry of the ACP registry ready to start.
    #[background]
    pub struct Ready {
        /// Its name.
        pub name: Option<String>,
        /// Its icon, an SVG's text.
        pub icon: Option<String>,
        /// The command it is started with.
        pub command: Vec<String>,
    }

    /// Makes the ACP registry's entry `id` ready to start: its icon
    /// fetched, and its binary downloaded and unpacked where it is
    /// started from one.
    #[background]
    pub async fn make_ready(id: String) -> Result<Ready, String> {
        crate::registry::make_ready(id).await
    }

    /// Fetches the ACP registry's index again, and says how many agents
    /// it lists.
    #[background]
    pub async fn fetch_index() -> Result<String, String> {
        crate::registry::fetch_index().await
    }

    /// Fetches the ACP registry's index to look at beside the one kept.
    #[background]
    pub async fn look_at_index() -> Result<(), String> {
        crate::registry::look_at_index().await
    }

    /// Keeps the ACP registry's index looked at in place of the one kept.
    #[background]
    pub async fn keep_looked_at() -> Result<(), String> {
        crate::registry::keep_looked_at().await
    }

    /// Fetches the icons of the ACP registry's entries that are not kept.
    #[background]
    pub async fn fetch_icons() -> Result<(), String> {
        crate::registry::fetch_missing_icons().await;
        Ok(())
    }

    /// Takes away what was unpacked of the ACP registry's entry `id`.
    #[background]
    pub async fn discard(id: String) -> Result<(), String> {
        crate::registry::discard_unpacked(id).await
    }

    use std::rc::Rc;

    use crate::client::{self, Session};
    use crate::summary::{Attention, Shown};

    use exports::horizon::ui::hosted_sessions;
    use exports::horizon_ext::agent::sessions;

    /// A session held: whoever holds it keeps the extension, and the
    /// process the session is on.
    struct Holding(Rc<Session>);

    impl Holding {
        fn new(session: Rc<Session>) -> Self {
            session.holders.set(session.holders.get() + 1);
            Self(session)
        }
    }

    impl Drop for Holding {
        fn drop(&mut self) {
            self.0.holders.set(self.0.holders.get() - 1);
            client::tidy();
        }
    }

    /// A session as another extension, or the view, holds it.
    pub struct Held {
        session: Holding,
        /// What gives its messages is started under: it ends with this.
        owner: horizon_ui::Owner,
    }

    impl Held {
        /// The session the agent names `id`, held: what the extension's own
        /// views and commands use it by, as another extension does by the
        /// interface.
        pub async fn resume(id: String) -> Result<Held, String> {
            let session = client::resume(&id).await?;
            Ok(Held::new(session))
        }

        fn new(session: Rc<Session>) -> Self {
            Held {
                session: Holding::new(session),
                owner: horizon_ui::Owner::new(),
            }
        }

        /// The session itself, which the extension's own view reads.
        pub fn session(&self) -> &Rc<Session> {
            &self.session.0
        }

        /// Turns the session's boolean option `id` on or off: the
        /// extension's own views set what the interface does not carry.
        pub async fn set_switch(&self, id: String, on: bool) -> Result<(), String> {
            self.session.0.set_switch(id, on).await
        }

        /// Stops the session's background terminal `terminal`: the
        /// extension's own view stops what the interface does not carry.
        pub fn cancel_terminal(&self, terminal: String) {
            self.session.0.cancel_terminal(terminal);
        }

        /// Stops the session's child `child`, a subagent it runs in the
        /// background.
        pub fn cancel_child(&self, child: String) {
            self.session.0.cancel_child(child);
        }
    }

    impl sessions::GuestSession for Held {
        fn id(&self) -> String {
            self.session.0.id.clone()
        }

        async fn prompt(&self, text: String) -> Result<(), String> {
            self.session.0.prompted(text, Vec::new()).await
        }

        fn messages(&self) -> (Vec<String>, wit_bindgen::StreamReader<String>) {
            let session = self.session.0.clone();
            let (past, mut seen) = session.messages_since(0);
            let (mut writer, reader) = wit_stream::new();
            self.owner.with(|| {
                horizon_ui::guest::spawn(async move {
                    loop {
                        let now = session.changes.now();
                        let (next, count) = session.messages_since(seen);
                        if next.is_empty() {
                            session.changes.past(now).await;
                            continue;
                        }
                        seen = count;
                        for message in next {
                            // (Whoever it was given to has let go of it.)
                            if writer.write_one(message).await.is_some() {
                                return;
                            }
                        }
                    }
                })
            });
            (past, reader)
        }

        fn approve(&self, tool_call: String) {
            self.session.0.approve(&tool_call);
        }

        fn choose(&self, tool_call: String, option_id: String) {
            self.session.0.choose(&tool_call, &option_id);
        }

        fn deny(&self, tool_call: String, reason: Option<String>) {
            self.session.0.deny(&tool_call, reason);
        }

        fn cancel(&self) {
            self.session.0.cancel();
        }

        async fn set_option(&self, id: String, value: String) -> Result<(), String> {
            self.session.0.set_option(id, value).await
        }

        async fn terminate(&self) {
            self.session.0.terminate().await;
        }
    }

    impl sessions::Guest for HorizonPlugin {
        type Session = Held;

        async fn start(start: sessions::SessionStart) -> Result<sessions::Session, String> {
            let session = client::start(client::Start {
                agent: start.agent.map(crate::agents::canonical_name),
                directory: start.directory,
                read_only_tools: start.read_only_tools,
                options: Vec::new(),
            })
            .await?;
            Ok(sessions::Session::new(Held::new(session)))
        }

        async fn resume(id: String) -> Result<Option<sessions::Session>, String> {
            let found = client::find(&id).await?;
            Ok(found.map(|session| sessions::Session::new(Held::new(session))))
        }

        fn session_of(token: String) -> Option<String> {
            client::session_of(&token)
        }
    }

    /// A session as the workspace keeps it.
    pub struct Kept {
        session: Holding,
        /// What the session list shows of it, following the session.
        summary: horizon_ui::Accessor<hosted_sessions::Summary>,
        /// What the summary, and what gives it, are made under: they go
        /// with this.
        owner: horizon_ui::Owner,
    }

    impl Kept {
        fn new(session: Rc<Session>) -> Self {
            let owner = horizon_ui::Owner::new();
            let summary = owner.with(|| {
                // The count of the session's changes, as a signal.
                let mut seen = session.changes.now();
                let (moved, set_moved) = horizon_ui::signal(seen);
                let watched = session.clone();
                horizon_ui::guest::spawn(async move {
                    loop {
                        watched.changes.past(seen).await;
                        seen = watched.changes.now();
                        set_moved.set(seen);
                    }
                });
                let read = session.clone();
                horizon_ui::Accessor::from(move || {
                    moved.get();
                    summary_of(&read)
                })
            });
            Self {
                session: Holding::new(session),
                summary,
                owner,
            }
        }
    }

    /// What the session list shows of `session`.
    fn summary_of(session: &Session) -> hosted_sessions::Summary {
        let summary = session.summary();
        let shown = Shown::of(summary.doing);
        // An agent of the ACP registry is shown by its entry's name and
        // icon.
        let entry = crate::registry::shown(session.agent_name());
        hosted_sessions::Summary {
            title: summary.title,
            directory: summary.directory,
            app: Some(
                entry.name.unwrap_or_else(|| {
                    crate::agents::display_name(session.agent_name()).to_string()
                }),
            ),
            icon: entry.icon,
            attention: shown.attention.map(|attention| match attention {
                Attention::Approval => hosted_sessions::Attention::Approval,
                Attention::Input => hosted_sessions::Attention::Input,
                Attention::Failed => hosted_sessions::Attention::Failed,
            }),
            working: shown.working,
            present: shown.present,
            finished: shown.finished,
            doing: shown.word.to_string(),
            detail: summary.detail,
        }
    }

    impl hosted_sessions::GuestSession for Kept {
        fn id(&self) -> String {
            self.session.0.id.clone()
        }

        fn summary(
            &self,
        ) -> (
            hosted_sessions::Summary,
            wit_bindgen::StreamReader<hosted_sessions::Summary>,
        ) {
            self.owner
                .with(|| horizon_ui::guest::give(self.summary, wit_stream::new()))
        }

        async fn terminate(&self) {
            self.session.0.terminate().await;
        }
    }

    impl hosted_sessions::Guest for HorizonPlugin {
        type Session = Kept;

        async fn start(
            start: hosted_sessions::SessionStart,
        ) -> Result<hosted_sessions::Session, String> {
            if let Some((name, _)) = start.named.first() {
                return Err(format!("nothing takes `--{name}`"));
            }
            // The agent named, else the one picked when there are several.
            let agent = match start.variant {
                Some(agent) => Some(crate::agents::canonical_name(agent)),
                None => {
                    let agents = crate::agents::agents();
                    match agents.len() > 1 {
                        true => Some(
                            (crate::chooser::ask(agents).await)
                                .ok_or_else(|| "no agent was chosen".to_string())?,
                        ),
                        false => None,
                    }
                }
            };
            let session = client::start(client::Start {
                agent,
                directory: start.directory,
                read_only_tools: false,
                options: Vec::new(),
            })
            .await?;
            if let Some(text) = start.prompt.filter(|text| !text.trim().is_empty()) {
                session.prompt(text);
            }
            Ok(hosted_sessions::Session::new(Kept::new(session)))
        }

        async fn resume(id: String) -> Result<hosted_sessions::Session, String> {
            let session = client::resume(&id).await?;
            Ok(hosted_sessions::Session::new(Kept::new(session)))
        }
    }

    // What the control plane asks of a session (`horizon approve` and the
    // rest, board #114): each answers what it did, or an error naming what
    // it could not find, and acts only on a session the extension holds.
    use horizon_ui::guest::job;

    #[command(
        title = "Refresh the Agent Registry",
        description = "Fetch the ACP registry's index again: its agents start at the versions it names now."
    )]
    pub async fn refresh_agent_registry() -> Result<String, String> {
        crate::registry::refresh().await
    }

    #[command(title = "Approve", description = "Allow what a session waits to do.")]
    pub async fn approve(session: String, tool_call: String) -> Result<String, String> {
        let held = held::running(session.clone()).await?;
        if !held.session().approve(&tool_call) {
            return Err(format!(
                "the session {session} has no approval waiting under {tool_call}"
            ));
        }
        Ok(String::new())
    }

    #[command(title = "Deny", description = "Refuse what a session waits to do.")]
    pub async fn deny(
        session: String,
        tool_call: String,
        reason: Option<String>,
    ) -> Result<String, String> {
        let held = held::running(session.clone()).await?;
        if !held.session().deny(&tool_call, reason) {
            return Err(format!(
                "the session {session} has no approval waiting under {tool_call}"
            ));
        }
        Ok(String::new())
    }

    #[command(title = "Stop a Turn", description = "Stop what a session is doing.")]
    pub async fn cancel_turn(session: String) -> Result<String, String> {
        let held = held::running(session).await?;
        held.session().cancel();
        Ok(String::new())
    }

    #[command(title = "Send", description = "Send a session a prompt.")]
    pub async fn send(session: String, text: String) -> Result<String, String> {
        let held = held::running(session).await?;
        // (The prompt is sent before this answers, so what follows it
        // reaches the session after it; what refuses it is said there.)
        if let Some(taken) = held.session().prompt_sent(text) {
            job(async move {
                let _held = held;
                taken.await;
            });
        }
        Ok(String::new())
    }

    #[command(title = "Set the Model", description = "Switch a session's model.")]
    pub async fn set_model(
        session: String,
        provider: String,
        model: String,
    ) -> Result<String, String> {
        set_model_of(session, provider, model).await?;
        Ok(String::new())
    }

    #[command(
        title = "Set the Effort",
        description = "Switch a session's reasoning effort."
    )]
    pub async fn set_effort(session: String, level: String) -> Result<String, String> {
        set_effort_of(session, level).await?;
        Ok(String::new())
    }

    /// The extension's own way to its sessions.
    mod held {
        pub use super::Held as Session;

        /// The session `id` the extension holds and that has not ended; one
        /// being resumed is waited for, and one held nowhere is not resumed.
        pub async fn running(id: String) -> Result<Session, String> {
            crate::client::held(&id).await.map(Session::new)
        }
    }

    /// The session the agent names `id`, and its model as what it sent so
    /// far folds into.
    async fn folded(
        id: &str,
    ) -> Result<
        (
            held::Session,
            horizon_session_model::agent_model::AgentModel,
        ),
        String,
    > {
        let session = held::running(id.to_string()).await?;
        let own = agent_client_protocol_schema::v2::SessionId::new(id.to_string());
        let mut model = horizon_session_model::agent_model::AgentModel::of_session(id.to_string());
        for message in session.session().messages_since(0).0 {
            if let Some(event) = crate::shown::event_of(&message, &own) {
                model.apply(event);
            }
        }
        Ok((session, model))
    }

    async fn set_model_of(
        session_id: String,
        provider: String,
        model: String,
    ) -> Result<(), String> {
        let (session, folded) = folded(&session_id).await?;
        let choices = folded.models;
        let entry = (choices.groups.iter())
            .filter(|group| group.name == provider)
            .flat_map(|group| group.entries.iter())
            .find(|entry| entry.name == model || entry.value == model);
        let Some(entry) = entry else {
            return Err(format!(
                "the session {session_id} offers no model {provider}/{model}"
            ));
        };
        session
            .session()
            .set_option(choices.config_id.clone(), entry.value.clone())
            .await
            .map_err(|error| format!("setting the model failed: {error}"))
    }

    async fn set_effort_of(session_id: String, level: String) -> Result<(), String> {
        let (session, folded) = folded(&session_id).await?;
        let Some(effort) = folded.effort else {
            return Err(format!(
                "the session {session_id} offers no effort level {level}"
            ));
        };
        let entry =
            (effort.choices.iter()).find(|entry| entry.name == level || entry.value == level);
        let Some(entry) = entry else {
            return Err(format!(
                "the session {session_id} offers no effort level {level}"
            ));
        };
        session
            .session()
            .set_option(effort.config_id.clone(), entry.value.clone())
            .await
            .map_err(|error| format!("setting the effort failed: {error}"))
    }

    /// The view of an agent session: the workspace's pane of it.
    /// A pane's view of one of the agent's sessions.
    #[view(pane, main)]
    pub mod session {
        use horizon_session_model::agent_model::actionable_pending_approval_identities_in;
        use horizon_ui::commands::Command;
        use horizon_ui::{Accessor, Component, El};

        use crate::agent::Held as Session;
        use crate::agent::exports::horizon_ext::agent::sessions::GuestSession;
        use crate::shown::Showing;

        /// What a pane keeps: the session it shows, by the workspace's
        /// id of it. A session not started has the `directory` it is to
        /// work in and the `project` that is in (its repository's root,
        /// or else the directory), and is `fresh` where its pane is made
        /// for the first time (`unstarted.rs`).
        #[derive(Clone)]
        pub struct State {
            pub session: String,
            pub directory: Option<String>,
            pub project: Option<String>,
            pub fresh: bool,
        }

        pub struct SessionView {
            /// What the workspace keeps of the pane: the session it shows,
            /// which does not change.
            pub state: Accessor<State>,
        }

        impl Component for SessionView {
            fn view(self) -> El {
                let SessionView { state } = self;
                let State {
                    session,
                    directory,
                    project,
                    fresh,
                } = state.get_untracked();
                let started = directory.is_none();
                let (view, showing) = match directory {
                    Some(directory) => {
                        let project = project.unwrap_or_else(|| directory.clone());
                        crate::unstarted::view(session, directory, project, fresh)
                    }
                    None => crate::shown::live(session),
                };
                let (approving, denying, cancelling) =
                    (showing.clone(), showing.clone(), showing.clone());
                let (models, efforts, others) = (showing.clone(), showing.clone(), showing.clone());
                let surfaces = showing;
                let ask = view.ask;
                let mut commands = vec![
                    Command::new(
                        "approve-tool-call",
                        "Approve Pending Tool Call",
                        move || {
                            oldest(&approving, |session, identity| {
                                session.approve(identity.to_string())
                            })
                        },
                    )
                    .description("Approve the pending tool call awaiting approval."),
                    Command::new("deny-tool-call", "Deny Pending Tool Call", move || {
                        oldest(&denying, |session, identity| {
                            session.deny(identity.to_string(), None)
                        })
                    })
                    .description("Deny the pending tool call awaiting approval."),
                    Command::new("cancel-agent-turn", "Cancel Agent Turn", move || {
                        if let Some(session) = cancelling.session.borrow().as_ref() {
                            session.cancel();
                        }
                    })
                    .description("Cancel the agent turn currently in flight."),
                    Command::new("switch-model", "Switch Model…", move || {
                        crate::picker::open(&models, crate::picker::Start::Providers)
                    })
                    .description("Switch the active agent session's provider and model."),
                    Command::new("switch-effort", "Switch Effort…", move || {
                        crate::picker::open(&efforts, crate::picker::Start::Effort)
                    })
                    .description("Switch how much the active agent session's model reasons."),
                    Command::new("session-options", "Session Options…", move || {
                        crate::options::open(&others)
                    })
                    .description(
                        "Switch the active agent session's other options, such as its \
                         approval mode.",
                    ),
                ];
                if started {
                    commands.push(
                        Command::new("open-surface", "Open the Last Surface Beside", move || {
                            if let Some(held) = surfaces.session.borrow().as_ref()
                                && let Some(name) = held.session().surfaces.last()
                            {
                                crate::surfaces::open_beside(&held.session().id, &name);
                            }
                        })
                        .description(
                            "Open what the agent showed last, a form or a table, in a pane \
                             beside this one.",
                        ),
                    );
                }
                if !started {
                    commands.push(
                        Command::new("open-past-session", "Open a Past Session…", move || {
                            ask.run(crate::view::Asked::OpenPast)
                        })
                        .description(
                            "Open one of the agent's past sessions in this directory in \
                             place of the one not started.",
                        ),
                    );
                }
                view.view().commands(commands)
            }
        }

        /// The oldest approval the session waits on, and the session.
        fn oldest(showing: &Showing, answer: impl FnOnce(&Session, &str)) {
            let pending = {
                let model = showing.model.borrow();
                actionable_pending_approval_identities_in(&model.frame.items)
            };
            let held = showing.session.borrow();
            if let (Some(session), Some(identity)) = (held.as_ref(), pending.first()) {
                answer(session, &identity.occurrence_id);
            }
        }
    }

    /// A surface an agent showed, in a pane of its own.
    #[view(pane, title = "Surface")]
    pub mod surface {
        use horizon_ui::{Accessor, Component, El};

        /// What a pane keeps: the session, by the workspace's id of it,
        /// and what its agent knows the surface by.
        #[derive(Clone)]
        pub struct State {
            pub session: String,
            pub surface: String,
        }

        pub struct SurfaceView {
            pub state: Accessor<State>,
        }

        impl Component for SurfaceView {
            fn view(self) -> El {
                let State { session, surface } = self.state.get_untracked();
                crate::surfaces::pane(session, surface)
            }
        }
    }

    /// The agents a session can be of, to install, remove and update.
    #[view(
        pane,
        title = "Agent Settings",
        icon = "../../crates/horizon-components/icons/phosphor/robot.svg"
    )]
    pub mod agents {
        pub struct Agents;

        impl horizon_ui::Component for Agents {
            fn view(self) -> horizon_ui::El {
                crate::manage::view()
            }
        }
    }
}

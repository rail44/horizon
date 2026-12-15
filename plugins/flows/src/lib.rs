//! Flows carried out (`docs/task-workflow-design.md`): each flow is a
//! session this extension hosts (`horizon:ui/hosted-sessions`), kept by
//! the workspace as any session is. Started, it is given the name of the
//! flow to carry out and what is asked of it; the session list shows the
//! step it is at and whether it waits on its person; terminated, it is
//! given up, and the sessions it started end.
//!
//! A flow kept as a file is found by its name (`found`). What carries it
//! out is `drive`; what is kept of it, and where, `running`.
//!
//! The decision model that tells how a step's turn ended is this
//! extension's own, in its settings; the key it is asked with is the
//! credentials extension's to put on the request:
//!
//! ```toml
//! [extension.flows.decision]
//! host = "https://api.liquid.ai/decisions"
//! model = "d1.3-ultra"
//! # How sure an answer is to be for the flow to go on by it.
//! confidence = 0.8
//! ```
#![cfg(target_family = "wasm")]

mod drive;
mod found;
mod running;
mod shown;

mod styles {
    horizon_ui::css_module! {"
        .flow { height: 100%; overflow: auto; padding: var(--u12) var(--u16);
            color: var(--text); font-size: var(--body-size); line-height: var(--body-line);
            white-space: pre-wrap; }
    "}
}

#[horizon_ui::plugin(
    name = "flows",
    title = "Flows",
    access(read = ["/", "{config}/flows"], write = ["{data}/flows"]),
    uses = [
        "settings",
        "session-control.open",
        "horizon-ext:agent/sessions",
        "horizon-ext:credentials/http"
    ],
    provides = ["horizon:ui/hosted-sessions"]
)]
mod flows {
    use horizon_flow::{Record, Why};

    use crate::{drive, found, running, shown};
    use exports::horizon::ui::hosted_sessions;

    /// The flows there are to start by name for one that works in
    /// `directory`, as JSON: each one's name, description and file, and
    /// what keeps one from being started. For the tools agents start
    /// flows with (`horizon mcp flows`).
    #[command(
        title = "List Flows",
        description = "Answer which flows there are to start in a directory."
    )]
    pub fn list_flows(directory: String) -> Result<String, String> {
        serde_json::to_string(&found::all(&directory)).map_err(|error| error.to_string())
    }

    /// Shows the session of the step the flow `flow` (the workspace's id
    /// of it) is at, in a pane of its own: where a flow that stopped is
    /// answered, and where what its session asks to do is approved.
    #[command(
        title = "Open Flow's Session",
        description = "Show the session of the step a flow is at, to answer or approve it."
    )]
    pub fn open_session(flow: String) -> Result<String, String> {
        drive::open(&flow)
    }

    /// A pane's view of a flow: what it does, what was asked of it, and
    /// the steps it has come to.
    #[view(pane)]
    pub mod flow {
        use horizon_ui::keys::Key;
        use horizon_ui::{Accessor, Component, El, el};

        use crate::{drive, running, shown, styles};

        /// What a pane keeps: the flow it shows, by the workspace's id of
        /// its session. One the workspace made for a flow not started has
        /// the `directory` it would work in.
        #[derive(Clone)]
        pub struct State {
            pub session: String,
            pub directory: Option<String>,
            pub project: Option<String>,
            pub fresh: bool,
        }

        pub struct FlowView {
            /// What the workspace keeps of the pane, which does not
            /// change.
            pub state: Accessor<State>,
        }

        impl Component for FlowView {
            fn view(self) -> El {
                let State {
                    session, directory, ..
                } = self.state.get_untracked();
                // A flow is started with its name and what is asked of
                // it, which a pane does not ask for.
                if directory.is_some() {
                    return el("div")
                        .class(styles::FLOW)
                        .text("No flow was started here.".to_string())
                        .title("Flow".to_string());
                }
                let (titled, opened) = (session.clone(), session.clone());
                el("div")
                    .class(styles::FLOW)
                    .attr("tabindex", "0")
                    .keys(vec![Key::new("enter", "open session", move || {
                        if let Err(error) = drive::open(&opened) {
                            eprintln!("flows: {error}");
                        }
                    })])
                    .text(move || {
                        running::follow();
                        shown::text(&session)
                    })
                    .title(move || {
                        running::follow();
                        (running::running(&titled))
                            .map(|running| shown::title(&running.flow.borrow()))
                            .unwrap_or_else(|| "Flow".to_string())
                    })
            }
        }
    }

    /// A flow as the workspace keeps it.
    pub struct Hosted {
        id: String,
        /// What its summary is given under: it goes with this.
        owner: horizon_ui::Owner,
    }

    impl Hosted {
        fn session(id: String) -> hosted_sessions::Session {
            hosted_sessions::Session::new(Hosted {
                id,
                owner: horizon_ui::Owner::new(),
            })
        }
    }

    impl Drop for Hosted {
        fn drop(&mut self) {
            running::let_go(&self.id);
        }
    }

    /// What the session list shows of the flow `id`.
    fn summary_of(id: &str) -> hosted_sessions::Summary {
        let running = running::running(id);
        let flow = running.as_ref().map(|running| running.flow.borrow());
        let Some(flow) = flow else {
            return hosted_sessions::Summary {
                title: None,
                directory: None,
                app: None,
                icon: None,
                doing: "unavailable".to_string(),
                detail: None,
                attention: None,
                working: false,
                present: false,
                finished: false,
            };
        };
        let stopped = flow.stopped();
        let approving = running.as_ref().is_some_and(|running| running.approving());
        let doing = match (flow.step(), stopped) {
            (_, Some(_)) => "stopped".to_string(),
            (Some(step), None) => step.to_string(),
            (None, None) => "finished".to_string(),
        };
        let detail = match (flow.step(), stopped) {
            (Some(step), Some(why)) => Some(format!("{step}: {}", shown::why(why))),
            (Some(step), None) if approving => {
                Some(format!("{step}: its session waits for an approval"))
            }
            (Some(step), None) => {
                let prompt = &flow.definition().steps[step].prompt;
                prompt.lines().next().map(str::to_string)
            }
            (None, _) => None,
        };
        let attention = stopped.map(|why| match why {
            Why::Asks => hosted_sessions::Attention::Input,
            Why::Unexpected | Why::Unsure { .. } | Why::Max => hosted_sessions::Attention::Blocked,
            Why::Failed { .. } => hosted_sessions::Attention::Failed,
        });
        let attention = attention.or(approving.then_some(hosted_sessions::Attention::Input));
        hosted_sessions::Summary {
            title: Some(shown::title(&flow)),
            directory: Some(flow.directory().to_string()),
            app: None,
            icon: None,
            doing,
            detail,
            attention,
            working: stopped.is_none() && !flow.finished(),
            present: true,
            finished: flow.finished(),
        }
    }

    impl hosted_sessions::GuestSession for Hosted {
        fn id(&self) -> String {
            self.id.clone()
        }

        fn summary(
            &self,
        ) -> (
            hosted_sessions::Summary,
            wit_bindgen::StreamReader<hosted_sessions::Summary>,
        ) {
            let id = self.id.clone();
            self.owner.with(|| {
                let summary = horizon_ui::Accessor::from(move || {
                    running::follow();
                    summary_of(&id)
                });
                horizon_ui::guest::give(summary, wit_stream::new())
            })
        }

        /// Gives the flow up: it is carried out no further, and the
        /// sessions it started end, as they did already where it ended
        /// of itself.
        async fn terminate(&self) {
            let Some(running) = running::running(&self.id) else {
                return;
            };
            running.stop();
            if !running.flow.borrow().finished() {
                drive::end_sessions(&running).await;
            }
        }
    }

    impl hosted_sessions::Guest for HorizonPlugin {
        type Session = Hosted;

        /// A flow started: the one `variant` names, or the one written out
        /// as `--definition`, asked `prompt`, its sessions working in
        /// `directory`. What keeps it from being carried out is said
        /// before anything is started.
        async fn start(
            start: hosted_sessions::SessionStart,
        ) -> Result<hosted_sessions::Session, String> {
            let mut written = None;
            for (name, value) in start.named {
                match name.as_str() {
                    "definition" => written = Some(value),
                    _ => return Err(format!("a flow takes no `--{name}`")),
                }
            }
            let definition = match (start.variant, written) {
                (Some(name), None) => found::named(&name, &start.directory)?,
                (None, Some(text)) => found::written(&text)?,
                (Some(_), Some(_)) => {
                    return Err("a flow is named or written out, not both".to_string());
                }
                (None, None) => return Err("no flow was named or written out".to_string()),
            };
            drive::decision()?;
            let id = uuid::Uuid::new_v4().to_string();
            let started = Record::Started {
                definition,
                request: start.prompt.unwrap_or_default(),
                directory: start.directory,
            };
            running::create(&id, &started)?;
            running::begin(&id, vec![started], drive::carry)?;
            Ok(Hosted::session(id))
        }

        /// The flow `id`, carried on from where its log has it.
        async fn resume(id: String) -> Result<hosted_sessions::Session, String> {
            if running::hold(&id).is_none() {
                running::begin(&id, running::kept(&id)?, drive::carry)?;
            }
            Ok(Hosted::session(id))
        }
    }
}

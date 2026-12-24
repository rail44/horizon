//! Flows carried out (`docs/task-workflow-design.md`): each flow is a
//! session this extension hosts (`horizon:ui/hosted-sessions`), kept by
//! the workspace as any session is. Started, it is given the name of the
//! flow to carry out and what is asked of it; the session list shows the
//! step it is at and whether it waits on its person; terminated, it is
//! given up, and the sessions it started end.
//!
//! A flow kept as a file is found by its name (`found`). What carries it
//! out is `drive`; what is kept of it, and where, `running`.
//! A session a step asks that is none of the flow's own is one kept across
//! flows (`kept`).
//!
//! A flow an agent's session started (`horizon mcp flows`) tells that
//! session where it stops, and that it has finished (`told`).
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
mod kept;
mod running;
mod shown;
mod told;

mod styles {
    horizon_ui::css_module! {"
        .flow { height: 100%; overflow: auto; padding: var(--u12) var(--u16);
            color: var(--text); font-size: var(--body-size); line-height: var(--body-line);
            white-space: pre-wrap; }
        .places { display: flex; flex-direction: column; gap: var(--u4);
            margin-top: var(--u12); }
        .place { padding: var(--u4) var(--u8); }
    "}
}

#[horizon_ui::plugin(
    name = "flows",
    title = "Flows",
    access(read = ["/", "{config}/flows"], write = ["{data}/flows"]),
    uses = [
        "horizon-ext:agent/sessions",
        "horizon-ext:credentials/http"
    ],
    provides = ["horizon:ui/hosted-sessions"]
)]
mod flows {
    use horizon_flow::{Place, Record, Why};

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
    pub async fn list_flows(directory: String) -> Result<String, String> {
        // (As a flow is started: from in a linked worktree, it works in the
        // repository.)
        let directory = found::repository(&directory);
        serde_json::to_string(&found::all(&directory)).map_err(|error| error.to_string())
    }

    /// How the flow `flow` stands, as JSON: the steps it is at, what it
    /// does at each, and what was said last. For the tools of the agents
    /// that start flows (`horizon mcp flows`).
    #[command(
        title = "Flow's Status",
        description = "Answer how a flow stands: the steps it is at, and why it stopped."
    )]
    pub async fn flow_status(flow: String) -> Result<String, String> {
        shown::status(&flow).map(|status| status.to_string())
    }

    /// Answers the session of `step`, where the flow `flow` has stopped,
    /// with `text`: the flow goes on by how the turn after ends.
    #[command(
        title = "Answer Flow",
        description = "Answer the session of a step a flow stopped at."
    )]
    pub async fn answer_flow(flow: String, step: String, text: String) -> Result<String, String> {
        drive::answer(&flow, &step, &text).await?;
        Ok(step)
    }

    /// Shows the session of `step`, which the flow `flow` (the
    /// workspace's id of it) is at, in a pane of its own: where a flow
    /// that stopped is answered, and where what its session asks to do is
    /// approved. With no step named, the first the flow waits on its
    /// person at, else the first it is at.
    #[command(
        title = "Open Flow's Session",
        description = "Show the session of a step a flow is at, to answer or approve it."
    )]
    pub fn open_session(flow: String, step: Option<String>) -> Result<String, String> {
        drive::open(&flow, step.as_deref())
    }

    /// A pane's view of a flow: what it does, what was asked of it, and
    /// the steps it has come to.
    #[view(pane)]
    pub mod flow {
        use horizon_components::{LIST_ROW, ROW_SELECTED, move_keys, stepped};
        use horizon_ui::keys::Key;
        use horizon_ui::{Accessor, Component, El, el, memo, signal};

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
                let (titled, opened, at) = (session.clone(), session.clone(), session.clone());
                // The steps the flow is at, a row each. The one chosen is
                // the one picked, while the flow is at it; else the first
                // the flow waits on its person at, else the first.
                let rows = Accessor::from(move || {
                    running::follow();
                    shown::rows(&at)
                });
                let (picked, set_picked) = signal(None::<String>);
                let chosen = memo(move |_| {
                    let rows = rows.get();
                    (picked.get())
                        .filter(|picked| rows.iter().any(|row| row.step == *picked))
                        .or_else(|| {
                            let waits = rows.iter().find(|row| row.waits);
                            waits.or(rows.first()).map(|row| row.step.clone())
                        })
                });
                let step = move |by: isize| {
                    let rows = rows.get_untracked();
                    let chosen = chosen.get_untracked();
                    let at = (rows
                        .iter()
                        .position(|row| Some(&row.step) == chosen.as_ref()))
                    .unwrap_or_default();
                    let to = stepped(at, rows.len(), by);
                    if let Some(row) = rows.get(to) {
                        set_picked.set(Some(row.step.clone()));
                    }
                };
                let places = rows.map_keyed(move |row| {
                    let step = row.with_untracked(|row| row.step.clone());
                    let (ours, picks) = (step.clone(), step);
                    el("div")
                        .class((styles::PLACE, LIST_ROW))
                        .class(move || {
                            (chosen.get().as_deref() == Some(&ours)).then_some(ROW_SELECTED)
                        })
                        .text(move || row.with(|row| row.line.clone()))
                        .on("pointerdown", move |_| set_picked.set(Some(picks.clone())))
                });
                el("div")
                    .class(styles::FLOW)
                    .attr("tabindex", "0")
                    .keys(vec![
                        move_keys(step),
                        Key::new("enter", "open session", move || {
                            let chosen = chosen.get_untracked();
                            if let Err(error) = drive::open(&opened, chosen.as_deref()) {
                                eprintln!("flows: {error}");
                            }
                        }),
                    ])
                    .child(el("div").text(move || {
                        running::follow();
                        shown::text(&session)
                    }))
                    .child(el("div").class(styles::PLACES).children(places))
                    .focus()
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
        use hosted_sessions::Attention;
        let Some(running) = running::running(id) else {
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
        let flow = running.flow.borrow();
        let places = flow.places();
        let stopped = places.iter().any(|place| place.stopped().is_some());
        let doing = match (places, stopped) {
            ([], _) => "finished".to_string(),
            (_, true) => "stopped".to_string(),
            // (The steps under way; a `join` step that waits for them
            // is not.)
            (places, false) => {
                let under_way: Vec<&str> = (places.iter())
                    .filter(|place| !place.joining())
                    .map(Place::step)
                    .collect();
                under_way.join(", ")
            }
        };
        let detail = match places {
            [] => None,
            // The one step it is at: what keeps it there, else what the
            // step asks.
            [place] => {
                let step = place.step();
                match shown::doing(&running, place) {
                    Some(doing) => Some(format!("{step}: {doing}")),
                    None => {
                        let prompt = &flow.definition().steps[step].prompt;
                        prompt.lines().next().map(str::to_string)
                    }
                }
            }
            // The steps side by side: what keeps each where it is.
            places => {
                let each: Vec<String> = (places.iter())
                    .filter(|place| !place.joining())
                    .map(|place| {
                        let doing = shown::doing(&running, place);
                        let doing = doing.unwrap_or_else(|| "under way".to_string());
                        format!("{}: {doing}", place.step())
                    })
                    .collect();
                Some(each.join("; "))
            }
        };
        // What most asks for its person, of the steps it is at.
        let asks = |place: &Place| match place.stopped() {
            Some(Why::Failed { .. }) => Some((0, Attention::Failed)),
            Some(Why::Asks) => Some((1, Attention::Input)),
            Some(Why::Unexpected | Why::Unsure { .. } | Why::Max | Why::Erred { .. }) => {
                Some((2, Attention::Blocked))
            }
            None if running.approving(place.step()) => Some((1, Attention::Input)),
            None => None,
        };
        let attention = (places.iter().filter_map(asks))
            .min_by_key(|(order, _)| *order)
            .map(|(_, attention)| attention);
        let under_way = |place: &Place| place.stopped().is_none() && !place.joining();
        hosted_sessions::Summary {
            title: Some(shown::title(&flow)),
            directory: Some(flow.directory().to_string()),
            app: None,
            icon: None,
            doing,
            detail,
            attention,
            working: places.iter().any(under_way),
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

        /// Gives the flow up: it is carried out no further, the steps it
        /// was at are recorded stopped, and the session that started it is
        /// told, where one did. The sessions it started end, where they
        /// have not already. Those kept across flows do not: it asks them
        /// no more.
        async fn terminate(&self) {
            let Some(running) = running::running(&self.id) else {
                return;
            };
            running.stop();
            let under_way: Vec<String> = (running.flow.borrow().places().iter())
                .filter(|place| place.stopped().is_none() && !place.joining())
                .map(|place| place.step().to_string())
                .collect();
            for step in under_way {
                running.note(Record::Stopped {
                    step,
                    why: Why::Failed {
                        error: "the flow's session was ended".to_string(),
                    },
                });
            }
            crate::kept::release_all(&self.id);
            drive::end_sessions(&running).await;
            // (A job of its own: it keeps the extension while the session
            // that started the flow is told, which may wait for its turn.)
            horizon_ui::guest::job(crate::told::tell_once(running.clone()));
        }
    }

    impl hosted_sessions::Guest for HorizonPlugin {
        type Session = Hosted;

        /// A flow started: the one `variant` names, or the one written out
        /// as `--definition`, asked `prompt`, its sessions working in
        /// `directory`. The agent's session `--token` is of is told how it
        /// goes. What keeps it from being carried out is said before
        /// anything is started.
        async fn start(
            start: hosted_sessions::SessionStart,
        ) -> Result<hosted_sessions::Session, String> {
            let (mut written, mut token) = (None, None);
            for (name, value) in start.named {
                match name.as_str() {
                    "definition" => written = Some(value),
                    "token" => token = Some(value),
                    _ => return Err(format!("a flow takes no `--{name}`")),
                }
            }
            let declared = found::declared(&start.directory)?;
            let definition = match (start.variant, written) {
                (Some(name), None) => found::named(&name, &start.directory, &declared)?,
                (None, Some(text)) => found::written(&text, &declared)?,
                (Some(_), Some(_)) => {
                    return Err("a flow is named or written out, not both".to_string());
                }
                (None, None) => return Err("no flow was named or written out".to_string()),
            };
            drive::decision()?;
            let kept = definition.kept(&declared);
            drive::check_routes(&definition, &kept)?;
            let upstream = match token {
                Some(token) => Some(
                    (crate::flows::horizon_ext::agent::sessions::session_of(&token))
                        .ok_or("`--token` is of no agent's session")?,
                ),
                None => None,
            };
            let id = uuid::Uuid::new_v4().to_string();
            let started = Record::Started {
                definition,
                request: start.prompt.unwrap_or_default(),
                directory: start.directory,
                kept,
                upstream,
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

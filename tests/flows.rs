//! Flows carried out by the flows extension
//! (`docs/task-workflow-design.md`): a flow started from the command
//! line is a session the extension hosts, its steps asked of sessions of
//! the scripted agent (`crates/horizon-scripted-agent`), and how each
//! turn ended told by a decision model the test answers for, asked
//! through the credentials extension.
//!
//! Needs the extensions built for `wasm32-wasip3`
//! (`scripts/extensions.sh build`) and the scripted agent
//! (`cargo build --workspace`).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use horizon::workspace::{Opening, Shell};
use horizon_control::contract::EnvelopeBody;
use horizon_ui::App;
use horizon_ui::testing::Driven;
use horizon_workspace::types::{Attention, Doing, HostedActivity};
use horizon_workspace::{SessionId, SessionKind};
use serde_json::{Value, json};

mod support;
use support::OnTheShell;

/// A flow of two sessions: what is written is reviewed, and fixed and
/// reviewed again while the review finds something.
const REVIEWED: &str = r#"
description = "Write a change and have it reviewed."
start = "write"

[sessions.writer]
role = "Writes the change."

[sessions.reviewer]
role = "Reviews the change."

[steps.write]
session = "writer"
prompt = "Write the change."
next = "review"

[steps.review]
session = "reviewer"
prompt = "Review the change."
on.pass = { when = "Nothing is to be fixed." }
on.findings = { when = "Something is to be fixed.", next = "fix" }

[steps.fix]
session = "writer"
prompt = "Fix what was found."
next = "review"
max = 2
"#;

/// A flow whose first step starts two side by side, each of a session of
/// its own, which a last step waits for.
const SIDE_BY_SIDE: &str = r#"
description = "Change both sides and put them together."
start = "plan"

[sessions.lead]
role = "Plans the change and puts it together."

[sessions.front]
role = "Changes the front."

[sessions.back]
role = "Changes the back."

[steps.plan]
session = "lead"
prompt = "Plan the change."
next = ["front", "back"]

[steps.front]
session = "front"
prompt = "Change the front."
next = "merge"

[steps.back]
session = "back"
prompt = "Change the back."
next = "merge"

[steps.merge]
session = "lead"
prompt = "Put the two together."
join = true
"#;

/// What the test's decision model was asked, in order: each request's
/// URL, its `Authorization`, and its body.
type Asked = Arc<Mutex<Vec<(String, String, Value)>>>;

struct Opened {
    app: App,
    shell: Shell,
    /// The test's own directory, gone with it.
    scratch: PathBuf,
    asked: Asked,
    /// The directory itself, dropped after the app and the shell.
    _scratch: tempfile::TempDir,
}

impl Driven for Opened {
    fn app(&self) -> &App {
        &self.app
    }
}

impl OnTheShell for Opened {
    fn shell(&self) -> &Shell {
        &self.shell
    }
}

/// Where a test keeps the flow `reviewed`.
enum Kept {
    /// In the project the flow works in (`.horizon/flows`).
    InProject,
    /// Beside the config file (`flows`).
    BesideConfig,
}

/// A shell with the flows extension and the two it uses, the agent's and
/// the credentials one. Its agent is the scripted one, with a session
/// for each asked of it. Its decision model is the test's: `decides` is
/// given each request's body and how many came before, and names the
/// outcome and how sure it is of it. The flow `reviewed` is `definition`,
/// kept where `kept` says.
fn open(
    kept: Kept,
    definition: &str,
    decides: impl Fn(&Value, usize) -> (&'static str, f64) + Send + Sync + 'static,
) -> Opened {
    open_routed(kept, definition, "", decides)
}

/// Two routes: the default agent as it starts, and the agent `other`
/// with a model and an effort of its own.
const ROUTES: &str = r#"
[[routes]]
name = "everyday"
suits = "Ordinary work."

[[routes]]
name = "hard"
suits = "Work that takes judgment."
agent = "other"
options = { model = "beta-1", effort = "low" }
"#;

/// [`open`], the flows extension's settings having `routes` too (as
/// TOML writes them under `[extension.flows]`), and the agent
/// extension's naming another agent, `other`: the scripted one, whose
/// answers begin `other: `. A decision the test names `!500` is an
/// answer the decision model fails to give.
fn open_routed(
    kept: Kept,
    definition: &str,
    routes: &str,
    decides: impl Fn(&Value, usize) -> (&'static str, f64) + Send + Sync + 'static,
) -> Opened {
    open_in(support::scratch(), kept, definition, routes, decides, None)
}

/// [`open_routed`] in `scratch_dir`, on `model` where one is given: a shell
/// opened again on the workspace one left, as after Horizon ends and
/// starts again.
fn open_in(
    scratch_dir: tempfile::TempDir,
    kept: Kept,
    definition: &str,
    routes: &str,
    decides: impl Fn(&Value, usize) -> (&'static str, f64) + Send + Sync + 'static,
    model: Option<horizon_workspace::Workspace>,
) -> Opened {
    let scratch = scratch_dir.path().to_path_buf();
    let project = scratch.join("project");
    let config_file = scratch.join("config").join("config.toml");
    let flows = match kept {
        Kept::InProject => project.join(".horizon").join("flows"),
        Kept::BesideConfig => scratch.join("config").join("flows"),
    };
    for directory in [&project, &flows] {
        std::fs::create_dir_all(directory).unwrap();
    }
    std::fs::write(flows.join("reviewed.toml"), definition).unwrap();
    // The data and the config file are the test's own: the shell lends
    // the extension the flows' logs in the one, and what is beside the
    // other.
    // SAFETY: nextest runs each test in a process of its own.
    unsafe {
        std::env::set_var("HORIZON_DATA_HOME", scratch.join("data"));
        std::env::set_var("HORIZON_CONFIG", &config_file);
    }

    let scripted = support::scripted_agent();
    let mut agents = horizon::agent_program::AgentProgram::own(scripted.clone());
    let scripted = scripted.to_string_lossy().into_owned();
    // (It keeps what it is asked, for a test to read.)
    let requests = scratch
        .join("requests.jsonl")
        .to_string_lossy()
        .into_owned();
    let unlisted = scratch.join("unlisted").to_string_lossy().into_owned();
    agents.own.args = [
        "--many",
        "--request-log",
        &requests,
        "--lists-unless",
        &unlisted,
    ]
    .map(str::to_string)
    .to_vec();
    // (The scripted agent starts no MCP server: what it is asked has the
    // arguments, for a test to call as the server would.)
    agents.mcp_servers = vec![horizon::agent_program::McpServer {
        name: "flows".to_string(),
        program: PathBuf::from("true"),
        args: vec!["--token".to_string(), "{token}".to_string()],
        trusted_descriptions: true,
    }];

    // The decision model: a System One `choice`, answered as `decides`
    // says.
    let asked = Asked::default();
    let (heard, decides) = (asked.clone(), Arc::new(decides));
    let fetcher: horizon::fetch::Fetcher = Arc::new(move |request| {
        let url = request.uri().to_string();
        let key = (request.headers().get("authorization"))
            .map(|value| value.to_str().unwrap().to_string())
            .unwrap_or_default();
        let body: Value = serde_json::from_slice(request.body()).unwrap_or_default();
        let mut heard = heard.lock().unwrap();
        let (choice, confidence) = decides(&body, heard.len());
        heard.push((url, key, body));
        let (status, said) = match choice {
            "!500" => (500, "it is down".to_string()),
            _ => {
                let answer = json!({
                    "model": "test",
                    "answers": { "outcome": {
                        "type": "choice", "choice": choice, "confidence": confidence,
                        "probabilities": {},
                    } },
                    "usage": {},
                });
                (200, answer.to_string())
            }
        };
        let (sent, given) = tokio::sync::mpsc::unbounded_channel();
        sent.send(said.into_bytes()).unwrap();
        Ok(http::Response::builder()
            .status(status)
            .body(given)
            .unwrap())
    });

    // The test's person has permitted the agent's program, and the
    // credentials extension its host and its command's program.
    let mut config = support::permitting("agent", &agents);
    let grant = horizon_config::RawExtensionGrant {
        fetch: vec!["decision.example".to_string()],
        start: vec!["sh".to_string()],
    };
    (config.grants.extension).insert("credentials".to_string(), grant);
    let settings = |text: &str| toml::from_str::<toml::Table>(text).expect("the settings");
    config.extension.insert(
        "credentials".to_string(),
        settings(
            r#"
            command = ["sh", "-c", "printf 'key-of-%s\n' \"$1\"", "sh"]
            hosts = { "decision.example" = "decision" }
            "#,
        ),
    );
    config.extension.insert(
        "flows".to_string(),
        settings(&format!(
            "decision = {{ host = \"https://decision.example/api/\", model = \"test-model\" }}\n\
             {routes}"
        )),
    );
    if !routes.is_empty() {
        let command = [
            &scripted,
            "--many",
            "--name",
            "other",
            "--request-log",
            &requests,
        ];
        let entry = toml::Table::from_iter([(
            "command".to_string(),
            toml::Value::from(command.map(str::to_string).to_vec()),
        )]);
        support::name_agent(&mut config, "other", &toml::to_string(&entry).unwrap());
    }

    let extensions = ["flows", "agent", "credentials"]
        .map(support::extension)
        .to_vec();
    let (app, shell, _) = support::open_shell(
        1200,
        800,
        Opening {
            extensions,
            agent_program: Some(Arc::new(agents)),
            starter: Some(Arc::new(horizon::process::Starter::default())),
            fetcher: Some(fetcher),
            config,
            model: model.unwrap_or_else(horizon_workspace::Workspace::mvp),
            ..Opening::default()
        },
    );
    let opened = Opened {
        app,
        shell,
        scratch,
        asked,
        _scratch: scratch_dir,
    };
    // (The extensions are read once the shell is drawn.)
    opened.until("the extensions", || opened.shell.extensions_read());
    opened
}

/// A decision model that is sure the review finds something the first
/// time and nothing after, and that every other step was done.
fn reviewing(body: &Value, _before: usize) -> (&'static str, f64) {
    let criteria = &body["questions"]["outcome"]["criteria"];
    let reviewed_before = body["state"]["said"]
        .as_str()
        .is_some_and(|said| said.contains("review #2"));
    match (criteria.get("pass").is_some(), reviewed_before) {
        (true, false) => ("findings", 0.95),
        (true, true) => ("pass", 0.95),
        (false, _) => ("done", 0.95),
    }
}

/// A decision model that is sure nothing keeps the flow from going on:
/// the review passes, and every other step was done.
fn passing(body: &Value, _before: usize) -> (&'static str, f64) {
    match body["questions"]["outcome"]["criteria"].get("pass") {
        Some(_) => ("pass", 0.9),
        None => ("done", 0.9),
    }
}

impl Opened {
    fn project(&self) -> PathBuf {
        self.scratch.join("project")
    }

    fn text(&self) -> String {
        horizon_ui::testing::text(&self.app)
    }

    /// `horizon new flows reviewed --prompt <request>`, from the project:
    /// the flow `reviewed` started, asked `request`.
    fn start(&self, request: &str) -> EnvelopeBody {
        self.answered(
            "new",
            self.new_flow(&["reviewed"], json!({ "prompt": request })),
        )
    }

    /// What `horizon new flows <arguments> <named>` asks, run in the
    /// project.
    fn new_flow(&self, arguments: &[&str], named: serde_json::Value) -> serde_json::Value {
        json!({
            "plugin": "flows", "arguments": arguments, "named": named,
            "directory": self.project(), "activate": true,
        })
    }

    /// The flow `reviewed` started, asked `request`: the workspace's
    /// session of it.
    fn started(&self, request: &str) -> SessionId {
        let answer = self.start(request);
        let EnvelopeBody::Ok {
            session_id: Some(named),
        } = answer
        else {
            panic!("{answer:?}");
        };
        SessionId::from_uuid(uuid::Uuid::parse_str(&named).unwrap())
    }

    /// What the session list shows `session` doing, and the line it says
    /// of it.
    fn doing(&self, session: SessionId) -> Option<(HostedActivity, Option<String>)> {
        let summary = self.model(|model| {
            (model.session_summaries().into_iter()).find(|summary| summary.id == session)
        })?;
        let activity = summary.activity?;
        match activity.doing {
            Doing::Hosted(hosted) => Some((hosted, activity.detail)),
            _ => None,
        }
    }

    /// Waits for the session list to show `session` as `state`, and
    /// returns the summary that did.
    fn until_doing(&self, session: SessionId, state: &str) -> (HostedActivity, Option<String>) {
        self.until_summary(session, state, |hosted, _| hosted.state == state)
    }

    /// Waits for the session list to show `session` as `state` and `met`
    /// hold of it, and returns the summary that did. A time-out says the
    /// last summary read.
    fn until_summary(
        &self,
        session: SessionId,
        what: &str,
        mut met: impl FnMut(&HostedActivity, Option<&str>) -> bool,
    ) -> (HostedActivity, Option<String>) {
        let found = std::cell::RefCell::new(None);
        self.until_with(
            what,
            || {
                let doing = self.doing(session);
                let matched = doing
                    .as_ref()
                    .is_some_and(|(hosted, detail)| met(hosted, detail.as_deref()));
                if matched {
                    *found.borrow_mut() = doing;
                }
                matched
            },
            || {
                format!(
                    "the last summary of {}: {:?}",
                    session.as_uuid(),
                    self.doing(session)
                )
            },
        );
        found.into_inner().expect("the summary read")
    }

    /// How many of the agent's sessions the agent was asked to end.
    fn closed(&self) -> usize {
        let requests = std::fs::read_to_string(self.scratch.join("requests.jsonl"));
        (requests.unwrap_or_default().lines())
            .filter(|line| line.contains("\"session/close\""))
            .count()
    }

    /// The config options the agents were asked to set, in order: each
    /// option's id and the value.
    fn options_set(&self) -> Vec<(String, String)> {
        let requests = std::fs::read_to_string(self.scratch.join("requests.jsonl"));
        (requests.unwrap_or_default().lines())
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|request| request["method"] == "session/set_config_option")
            .map(|request| {
                let params = &request["params"];
                let value = (params["value"].as_str())
                    .or_else(|| params["value"]["value"].as_str())
                    .unwrap_or_default();
                let id = params["configId"].as_str().unwrap_or_default();
                (id.to_string(), value.to_string())
            })
            .collect()
    }

    /// The routes the sessions of the flow `session` were started by, as
    /// its log has them: each session's name, its route's and how it
    /// came by it.
    fn routes(&self, session: SessionId) -> Vec<(String, String, String)> {
        (self.log(session).iter())
            .filter(|record| record["record"] == "session")
            .map(|record| {
                let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
                let route = &record["route"];
                (
                    text(&record["name"]),
                    text(&route["name"]),
                    text(&route["by"]),
                )
            })
            .collect()
    }

    /// The records the log of the flow `session` keeps.
    fn log(&self, session: SessionId) -> Vec<Value> {
        let path =
            (self.scratch.join("data/horizon/flows")).join(format!("{}.jsonl", session.as_uuid()));
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        (text.lines())
            .map(|line| serde_json::from_str(line).expect("a record"))
            .collect()
    }

    /// How many of the flow's own sessions its log says have ended.
    fn ended_sessions(&self, session: SessionId) -> usize {
        (self.log(session).iter())
            .filter(|record| record["record"] == "closed")
            .count()
    }

    /// The first record of a flow of `definition`.
    fn start_of(&self, definition: &str) -> Value {
        let definition = toml::from_str::<toml::Table>(definition).unwrap();
        json!({
            "record": "started", "definition": definition, "request": "add a flag",
            "directory": self.project(),
        })
    }

    /// Has the log of the flow `session` be `log`.
    fn write_log(&self, session: SessionId, log: &[u8]) {
        let logs = self.scratch.join("data/horizon/flows");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join(format!("{}.jsonl", session.as_uuid())), log).unwrap();
    }

    /// The workspace keeps the flow `session`, which it did not have, as
    /// its log has it.
    fn keep_flow(&self, session: SessionId) {
        (self.shell.set_model)
            .update(|model| model.register_detached_session(SessionKind::hosted("flows"), session));
        self.shell.keep_hosted("flows", session);
    }

    /// The workspace lets go of the flow `session`.
    fn let_go_of_flow(&self, session: SessionId) {
        self.shell.let_go_of_hosted(session);
        self.until("let go of", || !self.shell.keeps_hosted(session));
    }

    /// Whether the agent was asked a prompt with `text` a line of it.
    fn prompted(&self, text: &str) -> bool {
        let requests = std::fs::read_to_string(self.scratch.join("requests.jsonl"));
        (requests.unwrap_or_default().lines())
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|request| request["method"] == "session/prompt")
            .any(|request| {
                (request["params"]["prompt"][0]["text"].as_str())
                    .is_some_and(|asked| asked.lines().any(|line| line == text))
            })
    }

    /// The agent's session the flow `session` started for the
    /// definition's `name`, as its log has it.
    fn session_of(&self, session: SessionId, name: &str) -> String {
        (self.log(session).iter())
            .find(|record| record["record"] == "session" && record["name"] == name)
            .map(|record| record["id"].as_str().unwrap().to_string())
            .expect("the flow's session")
    }

    /// Runs the command `name` of `extension` with `arguments`, each a
    /// string.
    fn run(&self, extension: &str, name: &str, arguments: &[&str]) -> EnvelopeBody {
        let arguments: Vec<String> = (arguments.iter())
            .map(|argument| Value::String(argument.to_string()).to_string())
            .collect();
        self.answered(
            "plugin-command",
            json!({ "extension": extension, "name": name, "arguments": arguments }),
        )
    }

    /// Runs the flows extension's `open-session` for the flow `flow`:
    /// the session of `step`, or with none named, the one the flow picks.
    fn open_session(&self, flow: &str, step: Option<&str>) -> EnvelopeBody {
        let quoted = |text: &str| Value::String(text.to_string()).to_string();
        // (The arguments are WAVE: a step not named is `none`.)
        let step = step.map_or("none".to_string(), quoted);
        self.answered(
            "plugin-command",
            json!({
                "extension": "flows", "name": "open-session",
                "arguments": [quoted(flow), step],
            }),
        )
    }

    /// Whether a pane shows the agent's session `id`.
    fn shows(&self, id: &str) -> bool {
        let id = SessionId::from_uuid(uuid::Uuid::parse_str(id).unwrap());
        self.model(|model| {
            model.session_kind(id) == Some(SessionKind::hosted("agent"))
                && model.pane_location_for_session(id).is_some()
        })
    }
}

/// A flow started is carried from step to step to its end: each step is
/// asked of its session, the decision model tells how its turn ended, and
/// the flow goes where the definition says for that.
#[test]
fn a_flow_is_carried_from_step_to_step_to_its_end() {
    let opened = open(Kept::InProject, REVIEWED, reviewing);
    let session = opened.started("add a flag");
    let (hosted, _) = opened.until_doing(session, "finished");
    assert!(hosted.finished && !hosted.working, "{hosted:?}");
    assert_eq!(hosted.attention, None);

    // Its pane shows the steps it came to, and how each ended.
    let text = opened.text();
    for line in [
        "Write a change and have it reviewed.",
        "Asked: add a flag",
        "1. write (writer) -> done (0.95)",
        "2. review (reviewer) -> findings (0.95)",
        "3. fix (writer) -> done (0.95)",
        "4. review (reviewer) -> pass (0.95)",
        "Finished.",
    ] {
        assert!(text.contains(line), "no {line:?} in {text}");
    }

    // The decision model was asked through the credentials extension,
    // with its key, at System One's path under the host of the settings.
    let asked = opened.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 4);
    let (url, key, body) = &asked[1];
    assert_eq!(url, "https://decision.example/api/v1/systemone");
    assert_eq!(key, "Bearer key-of-decision");
    assert_eq!(body["model"], "test-model");
    let question = &body["questions"]["outcome"];
    assert_eq!(question["type"], "choice");
    let outcomes: Vec<&String> = question["criteria"].as_object().unwrap().keys().collect();
    assert_eq!(outcomes, ["asks", "findings", "pass", "unexpected"]);
    assert_eq!(body["state"]["request"], "add a flag");
    assert_eq!(body["state"]["step"], "Review the change.");
    // What the session said last is what it is told from: the scripted
    // agent says its prompt back, which carries what the step before
    // ended with.
    let said = body["state"]["said"].as_str().unwrap();
    assert!(said.contains("answer to: "), "{said}");
    assert!(said.contains("What the step before ended with:"), "{said}");

    // The two sessions are two of the agent's, each asked its own steps.
    let log = opened.log(session);
    let sessions: Vec<(&str, &str)> = (log.iter())
        .filter(|record| record["record"] == "session")
        .map(|record| {
            (
                record["name"].as_str().unwrap(),
                record["id"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(sessions.len(), 2, "{log:?}");
    assert_eq!((sessions[0].0, sessions[1].0), ("writer", "reviewer"));
    assert_ne!(sessions[0].1, sessions[1].1);
    // Each is told its role before the first it is asked, and not again.
    let told = opened.told_roles();
    assert_eq!(told.len(), 2, "{told:?}");
    assert!(told[0].ends_with(" write #1)"), "{told:?}");
    assert!(told[1].ends_with(" review #1)"), "{told:?}");
    // And both ended with the flow.
    opened.until("the sessions ended", || opened.closed() == 2);
}

/// A flow kept beside the config file is found by its name, where the
/// project has none of that name.
#[test]
fn a_flow_kept_beside_the_config_file_is_found() {
    let opened = open(Kept::BesideConfig, REVIEWED, passing);
    let session = opened.started("");
    opened.until_doing(session, "finished");
}

/// A flow stops where its session asks: the session list says it waits
/// on its person, and why.
#[test]
fn a_flow_stops_where_its_session_asks() {
    let opened = open(Kept::InProject, REVIEWED, |_, _| ("asks", 0.9));
    let session = opened.started("add a flag");
    let (hosted, detail) = opened.until_doing(session, "stopped");
    assert_eq!(hosted.attention, Some(Attention::Input));
    assert!(!hosted.working && !hosted.finished, "{hosted:?}");
    assert_eq!(detail.as_deref(), Some("write: its session stopped to ask"));
    let text = opened.text();
    assert!(
        text.contains("Stopped at write: its session stopped to ask."),
        "{text}"
    );
    assert_eq!(opened.asked.lock().unwrap().len(), 1);
}

/// An end the decision model is not sure enough of stops the flow.
#[test]
fn a_flow_stops_at_an_end_not_told_surely() {
    let opened = open(Kept::InProject, REVIEWED, |_, _| ("done", 0.5));
    let session = opened.started("");
    let (hosted, detail) = opened.until_doing(session, "stopped");
    assert_eq!(hosted.attention, Some(Attention::Blocked));
    let detail = detail.unwrap_or_default();
    assert!(detail.contains("`done`, but only 0.50 sure"), "{detail}");
}

/// A step that would be run more times than it may be stops the flow.
#[test]
fn a_flow_stops_at_a_step_run_as_often_as_it_may_be() {
    // The review finds something every time.
    let finds = |body: &Value, _: usize| match body["questions"]["outcome"]["criteria"].get("pass")
    {
        Some(_) => ("findings", 0.95),
        None => ("done", 0.95),
    };
    let opened = open(Kept::InProject, REVIEWED, finds);
    let session = opened.started("");
    let (hosted, detail) = opened.until_doing(session, "stopped");
    assert_eq!(hosted.attention, Some(Attention::Blocked));
    assert_eq!(
        detail.as_deref(),
        Some("fix: the step had been run as many times as it may be")
    );
    // write, review, and fix and review twice over.
    assert_eq!(opened.asked.lock().unwrap().len(), 6);
}

/// What is wrong with a flow is said before anything is started.
#[test]
fn a_flow_that_cannot_be_carried_out_is_not_started() {
    let wrong = REVIEWED.replace("next = \"review\"\nmax = 2", "next = \"reviews\"\nmax = 2");
    let opened = open(Kept::InProject, &wrong, |_, _| ("done", 0.9));
    let answer = opened.start("add a flag");
    let EnvelopeBody::Error(error) = &answer else {
        panic!("{answer:?}");
    };
    let said = format!("{error:?}");
    assert!(said.contains("`fix` goes on to `reviews`"), "{said}");
    assert!(opened.asked.lock().unwrap().is_empty());
    // (No log: nothing of it was kept.)
    let logs = std::fs::read_dir(opened.scratch.join("data/horizon/flows"));
    assert_eq!(logs.map_or(0, Iterator::count), 0);
}

/// A flow written out, not named, is started as one kept is: here, as
/// JSON, from the directory it was asked for from, which its sessions
/// work in.
#[test]
fn a_flow_written_out_is_started_where_it_was_asked_for() {
    let opened = open(Kept::BesideConfig, "", passing);
    let definition: Value =
        serde_json::to_value(toml::from_str::<toml::Table>(REVIEWED).unwrap()).unwrap();
    let named = json!({ "definition": definition.to_string(), "prompt": "add a flag" });
    let answer = opened.answered("new", opened.new_flow(&[], named));
    let EnvelopeBody::Ok {
        session_id: Some(named),
    } = answer
    else {
        panic!("{answer:?}");
    };
    let session = SessionId::from_uuid(uuid::Uuid::parse_str(&named).unwrap());
    opened.until_doing(session, "finished");
    let log = opened.log(session);
    assert_eq!(log[0]["record"], "started");
    assert_eq!(log[0]["directory"], json!(opened.project()));
    assert_eq!(log[0]["request"], "add a flag");
}

/// A flow is named or written out, one of the two; and given nothing it
/// does not take.
#[test]
fn a_flow_is_named_or_written_out() {
    let opened = open(Kept::InProject, REVIEWED, passing);
    let refused = |arguments: &[&str], named: Value| match opened
        .answered("new", opened.new_flow(arguments, named))
    {
        EnvelopeBody::Error(error) => error.message,
        answer => panic!("{answer:?}"),
    };
    let both = refused(&["reviewed"], json!({ "definition": REVIEWED }));
    assert!(both.contains("not both"), "{both}");
    let neither = refused(&[], json!({ "prompt": "add a flag" }));
    assert!(neither.contains("no flow was named"), "{neither}");
    let other = refused(&["reviewed"], json!({ "agent": "claude" }));
    assert!(other.contains("a flow takes no `--agent`"), "{other}");
    let wrong = refused(&[], json!({ "definition": "start = \"a\"" }));
    assert!(wrong.contains("missing field"), "{wrong}");
    assert!(opened.asked.lock().unwrap().is_empty());
}

/// The flows there are to start in a directory, as the flows extension's
/// command answers for the agents' tools: each one's name and what it is
/// for, and what keeps one that cannot be started from it.
#[test]
fn the_flows_there_are_to_start_are_listed() {
    let opened = open(Kept::InProject, REVIEWED, passing);
    let kept = opened.project().join(".horizon/flows");
    std::fs::write(kept.join("broken.toml"), "start = 1").unwrap();
    let directory = opened.project().display().to_string();
    let answer = opened.answered(
        "plugin-command",
        json!({
            "extension": "flows", "name": "list-flows",
            "arguments": [serde_json::to_string(&directory).unwrap()],
        }),
    );
    let EnvelopeBody::Answered { text } = answer else {
        panic!("{answer:?}");
    };
    let listed: Value = serde_json::from_str(&text).unwrap();
    let listed = listed.as_array().unwrap();
    assert_eq!(listed.len(), 2, "{listed:?}");
    assert_eq!(listed[0]["name"], "broken");
    assert!(listed[0]["wrong"].is_string(), "{listed:?}");
    assert_eq!(listed[1]["name"], "reviewed");
    assert_eq!(
        listed[1]["description"],
        "Write a change and have it reviewed."
    );
    assert_eq!(
        listed[1]["file"],
        kept.join("reviewed.toml").display().to_string()
    );
}

/// A flow the workspace kept from the last run is carried on from where
/// its log has it: here, its first step entered and nothing asked yet.
#[test]
fn a_flow_is_carried_on_from_its_log() {
    let opened = open(Kept::InProject, REVIEWED, passing);
    let definition: Value =
        serde_json::to_value(toml::from_str::<toml::Table>(REVIEWED).unwrap()).unwrap();
    let session = SessionId::new();
    let logs = opened.scratch.join("data/horizon/flows");
    std::fs::create_dir_all(&logs).unwrap();
    let records = [
        json!({
            "record": "started", "definition": definition, "request": "add a flag",
            "directory": opened.project(),
        }),
        json!({ "record": "prompted", "step": "write" }),
    ];
    let lines: String = records.iter().map(|record| format!("{record}\n")).collect();
    std::fs::write(logs.join(format!("{}.jsonl", session.as_uuid())), lines).unwrap();

    (opened.shell.set_model)
        .update(|model| model.register_detached_session(SessionKind::hosted("flows"), session));
    opened.shell.keep_hosted("flows", session);
    opened.until_doing(session, "finished");
    opened.until("the sessions ended", || opened.ended_sessions(session) == 2);
    let kinds: Vec<String> = (opened.log(session).iter())
        .map(|record| record["record"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        kinds,
        [
            "started", "prompted", "session", "ended", "moved", "prompted", "session", "ended",
            "moved", "closed", "closed"
        ]
    );
}

/// A flow under way, its step's session waiting for an approval, is carried
/// on from its log after Horizon ends and starts again: the workspace keeps
/// its session, the flow is carried out again, and the approval given in
/// the new run carries it on.
#[test]
fn a_flow_under_way_comes_back_after_a_restart() {
    let asks = REVIEWED.replace("prompt = \"Write the change.\"", "prompt = \"ask\"");
    let opened = open(Kept::InProject, &asks, passing);
    // (Started as `flow_start` starts one: in a tab of its own, not brought
    // to the front.)
    let mut named = opened.new_flow(&["reviewed"], json!({ "prompt": "" }));
    named["activate"] = json!(false);
    let answer = opened.answered("new", named);
    let EnvelopeBody::Ok {
        session_id: Some(named),
    } = answer
    else {
        panic!("{answer:?}");
    };
    let session = SessionId::from_uuid(uuid::Uuid::parse_str(&named).unwrap());
    opened.until_summary(session, "the approval asked for", |hosted, _| {
        hosted.attention.is_some()
    });
    let writer = opened.session_of(session, "writer");
    let saved = opened.model(|model| model.to_persisted_json().unwrap());
    let Opened {
        app,
        shell: _,
        scratch: _,
        asked: _,
        _scratch,
    } = opened;
    drop(app);
    // (The agent the new run starts lists the session the flow asked, as
    // the real one lists the sessions it kept.)
    // SAFETY: nextest runs each test in a process of its own.
    unsafe { std::env::set_var("HORIZON_SCRIPTED_SESSION", &writer) };
    let model = horizon_workspace::Workspace::from_persisted_json(&saved).unwrap();
    let opened = open_in(_scratch, Kept::InProject, &asks, "", passing, Some(model));
    // The workspace still has the flow's session, and the flow is carried
    // on from its log.
    let (hosted, _) = opened.until_summary(session, "the approval asked for again", |hosted, _| {
        hosted.attention.is_some()
    });
    assert_eq!(hosted.state, "write");
    assert_eq!(hosted.attention, Some(Attention::Input));
    let answer = opened.run("agent", "approve", &[&writer, "call-1000"]);
    std::assert_matches!(answer, EnvelopeBody::Answered { .. }, "{answer:?}");
    opened.until_doing(session, "finished");
}

/// A record cut short as Horizon ended is taken out of the log: those
/// written after it are read when the flow is carried on once more.
#[test]
fn a_record_cut_short_loses_none_after_it() {
    let opened = open(Kept::InProject, REVIEWED, passing);
    let session = SessionId::new();
    let started = opened.start_of(REVIEWED);
    // (Cut within a character: what is there of it is no text.)
    let cut = "{\"record\":\"ended\",\"step\":\"write\",\"said\":\"済".as_bytes();
    let mut log = format!("{started}\n").into_bytes();
    log.extend(&cut[..cut.len() - 1]);
    opened.write_log(session, &log);
    opened.keep_flow(session);
    opened.until_doing(session, "finished");
    opened.until("the sessions ended", || opened.ended_sessions(session) == 2);
    let written = opened.log(session);
    assert_eq!(written[0]["record"], "started");

    opened.let_go_of_flow(session);
    opened.shell.keep_hosted("flows", session);
    opened.until_doing(session, "finished");
    assert_eq!(opened.log(session), written);
    assert_eq!(opened.asked.lock().unwrap().len(), 2);
}

/// The sessions of a flow that has finished are ended when it is carried
/// on from its log, where Horizon ended before they were; those that were
/// are not asked for again.
#[test]
fn a_finished_flows_sessions_left_over_are_ended() {
    let opened = open(Kept::InProject, REVIEWED, passing);
    let writer = opened.answered(
        "new",
        json!({
            "plugin": "agent", "arguments": [], "named": {},
            "directory": opened.project(), "activate": true,
        }),
    );
    let EnvelopeBody::Ok {
        session_id: Some(writer),
    } = writer
    else {
        panic!("{writer:?}");
    };
    let session = SessionId::new();
    let records = [
        opened.start_of(REVIEWED),
        json!({ "record": "session", "name": "writer", "id": writer }),
        // (One that ended, which is not asked for.)
        json!({ "record": "session", "name": "reviewer", "id": uuid::Uuid::new_v4() }),
        json!({ "record": "closed", "name": "reviewer" }),
        json!({ "record": "prompted", "step": "write" }),
        json!({ "record": "ended", "step": "write", "said": "done", "users": 1 }),
        json!({
            "record": "moved", "step": "write", "outcome": "done", "confidence": 1.0, "to": [],
        }),
    ];
    let log: String = records.iter().map(|record| format!("{record}\n")).collect();
    opened.write_log(session, log.as_bytes());
    opened.keep_flow(session);
    opened.until("the session ended", || opened.ended_sessions(session) == 2);
    let closed = opened.closed_sessions();
    assert_eq!(opened.closed(), 1);
    assert!(closed.contains(&writer), "{closed}");
}

/// A flow terminated is given up: the workspace keeps it no more, and
/// the sessions it started end.
#[test]
fn a_flow_terminated_is_let_go_of() {
    let opened = open(Kept::InProject, REVIEWED, |_, _| ("asks", 0.9));
    let session = opened.started("add a flag");
    opened.until_doing(session, "stopped");
    assert!(opened.shell.keeps_hosted(session));
    assert_eq!(opened.closed(), 0);
    opened.shell.terminate_hosted(session);
    opened.until("let go of", || !opened.shell.keeps_hosted(session));
    // The session it had started ends with it.
    opened.until("the session ended", || opened.closed() == 1);
}

/// A flow that stopped where its session asked goes on once the session
/// has been answered: the session is opened in a pane of its own, as any
/// agent session, and the turn that answers it is told as the step's.
#[test]
fn a_stopped_flow_goes_on_once_its_session_is_answered() {
    // The first turn asks; every one after is as the flow hopes.
    let decides = |body: &Value, before: usize| match before {
        0 => ("asks", 0.9),
        _ => passing(body, before),
    };
    let opened = open(Kept::InProject, REVIEWED, decides);
    let session = opened.started("add a flag");
    opened.until_doing(session, "stopped");
    let text = opened.text();
    assert!(text.contains("Enter opens the session"), "{text}");
    let writer = opened.session_of(session, "writer");
    assert!(!opened.shows(&writer));

    let flow = session.as_uuid().to_string();
    let answer = opened.open_session(&flow, None);
    std::assert_matches!(answer, EnvelopeBody::Answered { ref text } if text == "writer", "{answer:?}");
    opened.until("the session's pane", || opened.shows(&writer));
    // (The workspace keeps it where the flow works.)
    let kept = SessionId::from_uuid(uuid::Uuid::parse_str(&writer).unwrap());
    let started_in =
        opened.model(|model| model.session_start_directory(kept).map(Path::to_path_buf));
    assert_eq!(started_in, Some(opened.project()));

    let answer = opened.run("agent", "send", &[&writer, "on the main branch"]);
    std::assert_matches!(answer, EnvelopeBody::Answered { .. }, "{answer:?}");
    opened.until_doing(session, "finished");
    opened.until("the sessions ended", || opened.ended_sessions(session) == 2);
    let asked = opened.asked.lock().unwrap();
    // The turn that answered is told as the step's own.
    let said = asked[1].2["state"]["said"].as_str().unwrap_or_default();
    assert!(said.contains("on the main branch"), "{said}");
    assert!(asked[1].2["questions"]["outcome"]["criteria"]["done"].is_string());
    let kinds: Vec<String> = (opened.log(session).iter())
        .map(|record| record["record"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        kinds,
        [
            "started", "prompted", "session", "ended", "stopped", "answered", "ended", "moved",
            "prompted", "session", "ended", "moved", "closed", "closed"
        ]
    );
    // What it was answered is kept, and the reviewer, another session, is
    // asked with it. (The scripted agent says its prompt back.)
    let ended: Vec<Value> = (opened.log(session).into_iter())
        .filter(|record| record["record"] == "ended")
        .collect();
    assert_eq!(ended[0].get("answer"), None);
    assert_eq!(ended[1]["answer"], "on the main branch");
    let reviewed = ended[2]["said"].as_str().unwrap_or_default();
    assert!(
        reviewed.contains("What it was answered:\n\non the main branch"),
        "{reviewed}"
    );
}

/// A turn that ends in an error stops the flow with what the agent told
/// of it, no end of it being told; once its session has been answered,
/// the step is under way again and is answered no more, and the turn the
/// answer is in is told as the step's.
#[test]
fn a_turn_that_ended_in_an_error_stops_its_flow_with_the_error() {
    let fails = REVIEWED.replace(
        "prompt = \"Write the change.\"",
        "prompt = \"Write the change.\\nfail usage cap reached\"",
    );
    let opened = open(Kept::InProject, &fails, passing);
    let session = opened.started("add a flag");
    let (hosted, detail) = opened.until_doing(session, "stopped");
    assert_eq!(hosted.attention, Some(Attention::Blocked));
    assert_eq!(
        detail.as_deref(),
        Some("write: its session's turn ended in an error: usage cap reached")
    );
    assert!(opened.asked.lock().unwrap().is_empty());
    let flow = session.as_uuid().to_string();
    assert_eq!(opened.status(&flow)["steps"][0]["state"], "stopped");

    // (Answered as its person answers it: the scripted agent takes a
    // `hold` only once it lets go, which a `flow_answer` would wait for.)
    let held = opened.scratch.join("let go");
    let hold = format!("hold {}", held.display());
    let writer = opened.session_of(session, "writer");
    let answer = opened.run("agent", "send", &[&writer, &hold]);
    std::assert_matches!(answer, EnvelopeBody::Answered { .. }, "{answer:?}");
    opened.until_said(session, "its session was answered, and is at work");
    assert_eq!(opened.status(&flow)["steps"][0]["state"], "under way");
    let again = opened.run("flows", "answer-flow", &[&flow, "write", "go on"]);
    std::assert_matches!(
        again,
        EnvelopeBody::Error(ref error) if error.message.contains("has been answered"),
        "{again:?}"
    );
    std::fs::write(&held, "").unwrap();
    opened.until_doing(session, "finished");
    let asked = opened.asked.lock().unwrap();
    assert_eq!(asked[0].2["state"]["said"], "let go");
    let ended: Vec<Value> = (opened.log(session).into_iter())
        .filter(|record| record["record"] == "ended")
        .collect();
    assert_eq!(ended[0]["error"], "usage cap reached");
    assert_eq!(ended[1].get("error"), None);
}

/// A step whose session waits for an approval is shown as waiting on its
/// person, not as stopped, and goes on once that is given.
#[test]
fn a_flow_says_its_session_waits_for_an_approval() {
    let asks = REVIEWED.replace("prompt = \"Write the change.\"", "prompt = \"ask\"");
    let opened = open(Kept::InProject, &asks, passing);
    let session = opened.started("");
    let (hosted, detail) = opened.until_summary(session, "the approval asked for", |hosted, _| {
        hosted.attention.is_some()
    });
    assert_eq!(hosted.state, "write");
    assert_eq!(hosted.attention, Some(Attention::Input));
    assert_eq!(
        detail.as_deref(),
        Some("write: its session waits for an approval")
    );
    assert!(opened.asked.lock().unwrap().is_empty());

    let writer = opened.session_of(session, "writer");
    let answer = opened.run("agent", "approve", &[&writer, "call-1000"]);
    std::assert_matches!(answer, EnvelopeBody::Answered { .. }, "{answer:?}");
    opened.until_doing(session, "finished");
    let asked = opened.asked.lock().unwrap();
    assert_eq!(asked[0].2["state"]["said"], "approved");
}

/// A flow that stopped is carried on from its log as one that waits for
/// its session to be answered.
#[test]
fn a_stopped_flow_resumed_waits_to_be_answered() {
    let opened = open(Kept::InProject, REVIEWED, |body, before| match before {
        0 => ("asks", 0.9),
        _ => passing(body, before),
    });
    let session = opened.started("add a flag");
    opened.until_doing(session, "stopped");
    let writer = opened.session_of(session, "writer");
    // (The scripted agent lists no sessions, so one nothing holds cannot
    // be held again: the workspace holds this one, in its pane.)
    let flow = session.as_uuid().to_string();
    opened.open_session(&flow, None);
    opened.until("the session's pane", || opened.shows(&writer));
    // The workspace lets go of the flow and keeps it again.
    opened.shell.let_go_of_hosted(session);
    opened.until("let go of", || !opened.shell.keeps_hosted(session));
    opened.shell.keep_hosted("flows", session);
    opened.until_doing(session, "stopped");
    let answer = opened.run("agent", "send", &[&writer, "go on"]);
    std::assert_matches!(answer, EnvelopeBody::Answered { .. }, "{answer:?}");
    opened.until_doing(session, "finished");
}

/// Steps a step starts side by side are under way at once. One that
/// stops leaves the other to go on to the step that waits for both, which
/// is run, with what each ended with, once the one that stopped has been
/// answered.
#[test]
fn steps_side_by_side_are_carried_out_at_once_and_waited_for() {
    // The front asks until it has been told the colour; every other turn
    // is done.
    let decides = |body: &Value, _: usize| {
        let said = body["state"]["said"].as_str().unwrap_or_default();
        match body["state"]["step"] == "Change the front." && !said.contains("blue") {
            true => ("asks", 0.9),
            false => ("done", 0.9),
        }
    };
    let opened = open(Kept::InProject, SIDE_BY_SIDE, decides);
    let session = opened.started("change both");
    let moved_from = |step: &str| {
        (opened.log(session).iter())
            .find(|record| record["record"] == "moved" && record["step"] == step)
            .cloned()
    };
    // (The front waits to be answered, and the back has moved on to the
    // step that waits for both.)
    let (hosted, detail) = opened.until_summary(
        session,
        "the front stopped and the back moved on",
        |hosted, detail| {
            hosted.state == "stopped"
                && !hosted.working
                && detail == Some("front: its session stopped to ask")
        },
    );
    assert_eq!(hosted.attention, Some(Attention::Input));
    assert!(!hosted.working && !hosted.finished, "{hosted:?}");
    assert_eq!(detail.as_deref(), Some("front: its session stopped to ask"));
    assert_eq!(moved_from("plan").unwrap()["to"], json!(["front", "back"]));
    assert_eq!(moved_from("back").unwrap()["to"], json!(["merge"]));

    // The two were asked before either's turn was told to have ended.
    let log = opened.log(session);
    let prompted: Vec<usize> = (log.iter().enumerate())
        .filter(|(_, record)| record["record"] == "prompted")
        .map(|(at, _)| at)
        .collect();
    let steps: Vec<&str> = (prompted.iter())
        .map(|at| log[*at]["step"].as_str().unwrap())
        .collect();
    // (The last step waits: it has not been asked.)
    assert_eq!(steps, ["plan", "front", "back"]);
    assert_eq!(prompted[2], prompted[1] + 1, "{log:?}");

    // The pane has a row for each step the flow is at.
    let text = opened.text();
    for line in [
        "front (front): stopped, its session stopped to ask.",
        "Enter opens the session.",
        "merge (lead): waits for the steps beside it.",
    ] {
        assert!(text.contains(line), "no {line:?} in {text}");
    }

    // The session opened with no step named is the one the flow waits on
    // its person at.
    let front = opened.session_of(session, "front");
    let flow = session.as_uuid().to_string();
    let answer = opened.open_session(&flow, None);
    std::assert_matches!(answer, EnvelopeBody::Answered { ref text } if text == "front", "{answer:?}");
    opened.until("the session's pane", || opened.shows(&front));
    let answer = opened.run("agent", "send", &[&front, "blue"]);
    std::assert_matches!(answer, EnvelopeBody::Answered { .. }, "{answer:?}");
    opened.until_doing(session, "finished");

    // The last step was asked with what each of the two ended with.
    let asked = opened.asked.lock().unwrap();
    let merged = (asked.iter())
        .find(|(_, _, body)| body["state"]["step"] == "Put the two together.")
        .expect("the last step's turn told");
    let said = merged.2["state"]["said"].as_str().unwrap_or_default();
    for part in [
        "What the steps before ended with:",
        "`front`:",
        "`back`:",
        "blue",
    ] {
        assert!(said.contains(part), "no {part:?} in {said}");
    }
    drop(asked);
    opened.until("the sessions ended", || opened.closed() == 3);
}

/// The session of a step named is the one opened, of those the flow is
/// at side by side.
#[test]
fn the_session_of_a_step_named_is_opened() {
    let opened = open(Kept::InProject, SIDE_BY_SIDE, |body, _| {
        match body["state"]["step"] == "Plan the change." {
            true => ("done", 0.9),
            false => ("asks", 0.9),
        }
    });
    let session = opened.started("");
    let parts = [
        "front: its session stopped to ask",
        "back: its session stopped to ask",
    ];
    let (hosted, detail) = opened.until_summary(session, "both steps stopped", |hosted, detail| {
        hosted.state == "stopped"
            && detail.is_some_and(|detail| parts.iter().all(|part| detail.contains(part)))
    });
    assert_eq!(hosted.attention, Some(Attention::Input));
    let detail = detail.unwrap_or_default();
    for part in parts {
        assert!(detail.contains(part), "no {part:?} in {detail}");
    }
    let (front, back) = (
        opened.session_of(session, "front"),
        opened.session_of(session, "back"),
    );
    // In the flow's pane, the row chosen is the first the flow waits at;
    // `j` chooses the next, and Enter opens its session.
    opened.key(keyboard_types::Key::Character("j".into()));
    opened.key(keyboard_types::Key::Named(keyboard_types::NamedKey::Enter));
    opened.until("the session's pane", || opened.shows(&back));
    assert!(!opened.shows(&front));
    // And the command opens the one it is told.
    let flow = session.as_uuid().to_string();
    let answer = opened.open_session(&flow, Some("front"));
    std::assert_matches!(answer, EnvelopeBody::Answered { ref text } if text == "front", "{answer:?}");
    opened.until("the session's pane", || opened.shows(&front));
    // A step the flow is not at has no session to open.
    let answer = opened.open_session(&flow, Some("merge"));
    std::assert_matches!(answer, EnvelopeBody::Error { .. }, "{answer:?}");
}

/// Whether the decision model is asked to pick a route: its choices are
/// the routes' names.
fn picks(body: &Value) -> bool {
    body["questions"]["outcome"]["criteria"]
        .get("hard")
        .is_some()
}

/// A session whose flow names its route is started by it: of the route's
/// agent, with the route's options set in the order they are written in.
#[test]
fn a_session_is_started_by_the_route_its_flow_names() {
    let named = REVIEWED
        .replace("[sessions.writer]", "[sessions.writer]\nroute = \"hard\"")
        .replace(
            "[sessions.reviewer]",
            "[sessions.reviewer]\nroute = \"everyday\"",
        );
    let opened = open_routed(Kept::InProject, &named, ROUTES, passing);
    let session = opened.started("add a flag");
    opened.until_doing(session, "finished");

    let by = |name: &str, route: &str| {
        (
            name.to_string(),
            route.to_string(),
            "definition".to_string(),
        )
    };
    assert_eq!(
        opened.routes(session),
        [by("writer", "hard"), by("reviewer", "everyday")]
    );
    let set = |id: &str, value: &str| (id.to_string(), value.to_string());
    assert_eq!(
        opened.options_set(),
        [set("model", "beta-1"), set("effort", "low")]
    );
    // The writer is of the other agent, and the reviewer of the default.
    let log = opened.log(session);
    let said = |step: &str| {
        (log.iter())
            .find(|record| record["record"] == "ended" && record["step"] == step)
            .map(|record| record["said"].as_str().unwrap().to_string())
            .expect("the step's turn ended")
    };
    assert!(said("write").starts_with("other: "), "{}", said("write"));
    assert!(!said("review").starts_with("other: "), "{}", said("review"));
    // (No route was picked: the decision model told the turns' ends only.)
    let asked = opened.asked.lock().unwrap().clone();
    assert!(asked.iter().all(|(_, _, body)| !picks(body)), "{asked:?}");
    let text = opened.text();
    let line = "Started writer by the route hard: the flow names it.";
    assert!(text.contains(line), "{text}");
}

/// A session whose flow names no route is started by the one the
/// decision model picks for what it is asked first; by the first where
/// the model is not sure enough.
#[test]
fn a_route_is_picked_for_what_a_session_is_asked_first() {
    let opened = open_routed(Kept::InProject, REVIEWED, ROUTES, |body, _| {
        let writer = body["state"]["role"] == "Writes the change.";
        match (picks(body), writer) {
            (true, true) => ("hard", 0.9),
            (true, false) => ("hard", 0.3),
            (false, _) => passing(body, 0),
        }
    });
    let session = opened.started("add a flag");
    opened.until_doing(session, "finished");

    let by =
        |name: &str, route: &str, by: &str| (name.to_string(), route.to_string(), by.to_string());
    assert_eq!(
        opened.routes(session),
        [
            by("writer", "hard", "picked"),
            by("reviewer", "everyday", "first")
        ]
    );
    // It was asked once for each session, told the session's role and
    // what it is asked, to pick among the routes by what each suits.
    let asked = opened.asked.lock().unwrap().clone();
    let picking: Vec<&Value> = (asked.iter())
        .map(|(_, _, body)| body)
        .filter(|body| picks(body))
        .collect();
    assert_eq!(picking.len(), 2, "{asked:?}");
    assert_eq!(picking[0]["state"]["role"], "Writes the change.");
    let first = picking[0]["state"]["asked"].as_str().unwrap();
    assert!(first.contains("add a flag"), "{first}");
    assert_eq!(
        picking[0]["questions"]["outcome"]["criteria"],
        json!({ "everyday": "Ordinary work.", "hard": "Work that takes judgment." })
    );
    let text = opened.text();
    assert!(
        text.contains("Started reviewer by the route everyday: the first, none being picked"),
        "{text}"
    );
}

/// Where the decision model cannot be asked, or names no route, a
/// session is started by the first route.
#[test]
fn a_session_no_route_is_picked_for_is_started_by_the_first() {
    let opened = open_routed(Kept::InProject, REVIEWED, ROUTES, |body, _| {
        let writer = body["state"]["role"] == "Writes the change.";
        match (picks(body), writer) {
            (true, true) => ("!500", 0.0),
            (true, false) => ("another", 0.9),
            (false, _) => passing(body, 0),
        }
    });
    let session = opened.started("add a flag");
    opened.until_doing(session, "finished");
    let by = |name: &str| {
        (
            name.to_string(),
            "everyday".to_string(),
            "first".to_string(),
        )
    };
    assert_eq!(opened.routes(session), [by("writer"), by("reviewer")]);
    let log = opened.log(session);
    let why: Vec<&str> = (log.iter())
        .filter(|record| record["record"] == "session")
        .map(|record| record["route"]["why"].as_str().unwrap())
        .collect();
    assert!(why[0].contains("answered 500"), "{why:?}");
    assert!(why[1].contains("`another`, which is no route"), "{why:?}");
}

/// With one route, every session is started by it, and none is picked.
#[test]
fn the_only_route_is_every_sessions() {
    let only = r#"
        [[routes]]
        name = "hard"
        suits = "Any work."
        agent = "other"
    "#;
    let opened = open_routed(Kept::InProject, REVIEWED, only, passing);
    let session = opened.started("add a flag");
    opened.until_doing(session, "finished");
    let by = |name: &str| (name.to_string(), "hard".to_string(), "only".to_string());
    assert_eq!(opened.routes(session), [by("writer"), by("reviewer")]);
    assert!(opened.options_set().is_empty());
}

/// A flow that names a route the settings do not have is not started.
#[test]
fn a_flow_of_a_route_the_settings_do_not_have_is_not_started() {
    let named = REVIEWED.replace("[sessions.writer]", "[sessions.writer]\nroute = \"cheap\"");
    let opened = open_routed(Kept::InProject, &named, ROUTES, passing);
    let answer = opened.start("add a flag");
    let EnvelopeBody::Error(error) = &answer else {
        panic!("{answer:?}");
    };
    let said = format!("{error:?}");
    assert!(
        said.contains("`writer` names the route `cheap`, which the settings do not have"),
        "{said}"
    );
    assert!(opened.asked.lock().unwrap().is_empty());
}

/// A route whose option the agent refuses fails the step: the session
/// started for it is ended, and is not the flow's.
#[test]
fn a_route_whose_option_is_refused_fails_the_step() {
    let refused = r#"
        [[routes]]
        name = "odd"
        suits = "Any work."
        options = { model = "alpha-2", speed = "fast" }
    "#;
    let opened = open_routed(Kept::InProject, REVIEWED, refused, passing);
    let session = opened.started("add a flag");
    let (hosted, detail) = opened.until_doing(session, "stopped");
    assert_eq!(hosted.attention, Some(Attention::Failed));
    let detail = detail.unwrap_or_default();
    assert!(
        detail.contains("the route `odd` sets `speed` to `fast`, which the agent refused"),
        "{detail}"
    );
    // (The session it started is ended: asked of the agent, and in the
    // flow's log.)
    opened.until("the session ended", || {
        opened.closed() == 1 && opened.ended_sessions(session) == 1
    });
    // It was asked nothing, and is the flow's no more.
    assert!(opened.told_roles().is_empty());
    assert_eq!(opened.closed(), 1);
    assert_eq!(opened.ended_sessions(session), 1);
}

/// The flow `reviewed` whose review is asked of `owner`, a session that
/// is none of its own.
fn reviewed_by_owner() -> String {
    REVIEWED
        .replace("[sessions.reviewer]\nrole = \"Reviews the change.\"\n", "")
        .replace("session = \"reviewer\"", "session = \"owner\"")
}

/// A flow given up while the session of its step is being made ready ends
/// that session too.
#[test]
fn a_session_not_yet_asked_ends_with_its_flow() {
    let waits = r#"
[[routes]]
name = "slow"
suits = "Any work."
options = { model = "never" }
"#;
    let opened = open_routed(Kept::InProject, REVIEWED, waits, passing);
    let session = opened.started("add a flag");
    opened.until("the option asked for", || !opened.options_set().is_empty());
    assert_eq!(opened.closed(), 0);
    opened.shell.terminate_hosted(session);
    opened.until("the session ended", || opened.closed() == 1);
}

/// `horizon`, what Horizon's own agent was called, is its name in a route
/// as it is in the settings and on the command line.
#[test]
fn a_route_names_horizons_own_agent_as_it_was_called() {
    let routes = r#"
[[routes]]
name = "everyday"
suits = "Any work."
agent = "horizon"
"#;
    let opened = open_routed(Kept::InProject, REVIEWED, routes, passing);
    let session = opened.started("add a flag");
    opened.until_doing(session, "finished");
}

/// A step whose session refuses its prompt has failed, and the flow says
/// why.
#[test]
fn a_step_whose_prompt_is_refused_fails() {
    let opened = open(Kept::InProject, REVIEWED, passing);
    let session = opened.started("refuse");
    let (hosted, detail) = opened.until_doing(session, "stopped");
    assert_eq!(hosted.attention, Some(Attention::Failed));
    let detail = detail.unwrap_or_default();
    assert!(
        detail.contains("the session `writer` refused what it was asked: not now"),
        "{detail}"
    );
}

/// The flows listed from in a linked worktree are those that start there:
/// its repository's.
#[test]
fn the_flows_listed_in_a_worktree_are_its_repositorys() {
    let opened = open(Kept::InProject, REVIEWED, passing);
    std::fs::create_dir_all(opened.project().join(".git/worktrees/side")).unwrap();
    let worktree = opened.scratch.join("side");
    let flows = worktree.join(".horizon/flows");
    std::fs::create_dir_all(&flows).unwrap();
    std::fs::write(flows.join("only-here.toml"), REVIEWED).unwrap();
    let linked = opened.project().join(".git/worktrees/side");
    std::fs::write(
        worktree.join(".git"),
        format!("gitdir: {}\n", linked.display()),
    )
    .unwrap();
    // (As git lays a linked worktree's metadata out: what it shares with
    // the repository it is linked from.)
    std::fs::write(linked.join("commondir"), "../..\n").unwrap();
    let directory = worktree.to_string_lossy().into_owned();
    let EnvelopeBody::Answered { text } = opened.run("flows", "list-flows", &[&directory]) else {
        panic!("no list");
    };
    let listed: Value = serde_json::from_str(&text).unwrap();
    let names: Vec<&str> = (listed.as_array().unwrap().iter())
        .map(|flow| flow["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["reviewed"]);
    let mut asked = opened.new_flow(&["reviewed"], json!({ "prompt": "add a flag" }));
    asked["directory"] = json!(worktree);
    let started = opened.answered("new", asked);
    std::assert_matches!(started, EnvelopeBody::Ok { .. }, "{started:?}");
}

/// One route, which every session is started by.
const ONE_ROUTE: &str = r#"
[[routes]]
name = "everyday"
suits = "Any work."
"#;

/// `owner`, declared as a session kept across flows.
const OWNER: &str = "[owner]\nrole = \"Owns the domain.\"\nroute = \"everyday\"\n";

impl Opened {
    /// Declares the sessions kept across flows as `text` does, in the
    /// project (`.horizon/sessions.toml`).
    fn declare(&self, text: &str) {
        std::fs::write(self.project().join(".horizon/sessions.toml"), text).unwrap();
    }

    /// The sessions the agent was asked to end.
    fn closed_sessions(&self) -> String {
        let requests = std::fs::read_to_string(self.scratch.join("requests.jsonl"));
        (requests.unwrap_or_default().lines())
            .filter(|line| line.contains("\"session/close\""))
            .collect()
    }

    /// Waits for the session list to say `line` of `session`, and returns
    /// the summary that did.
    fn until_said(&self, session: SessionId, line: &str) -> (HostedActivity, Option<String>) {
        self.until_summary(session, line, |_, detail| {
            detail.is_some_and(|detail| detail.contains(line))
        })
    }
}

/// A session kept across flows is started by the first flow that asks
/// it, and is the next flow's too: no flow's end ends it.
#[test]
fn a_session_kept_across_flows_is_the_next_flows_too() {
    let flow = reviewed_by_owner();
    let opened = open_routed(Kept::InProject, &flow, ONE_ROUTE, passing);
    opened.declare(OWNER);
    let first = opened.started("add a flag");
    opened.until_doing(first, "finished");
    let second = opened.started("add another");
    opened.until_doing(second, "finished");

    let owner = opened.session_of(first, "owner");
    assert_eq!(opened.session_of(second, "owner"), owner);
    assert_ne!(
        opened.session_of(first, "writer"),
        opened.session_of(second, "writer")
    );
    // It is told its role once, by the first: a writer is for each flow.
    assert_eq!(opened.told_roles().len(), 3);
    // It was started by the route it is declared with, by the first.
    let route = |flow| {
        (opened.routes(flow).into_iter())
            .find(|(name, _, _)| name == "owner")
            .map(|(_, route, by)| (route, by))
    };
    assert_eq!(
        route(first),
        Some(("everyday".to_string(), "definition".to_string()))
    );
    assert_eq!(route(second), Some((String::new(), String::new())));
    // Each flow's own session ended with it, and the one kept did not.
    opened.until("the writers ended", || opened.closed() == 2);
    let closed = opened.closed_sessions();
    assert!(!closed.contains(&owner), "{closed}");
    // The second flow's review is a turn of the session the first's was.
    let asked = opened.asked.lock().unwrap().clone();
    let said = asked[3].2["state"]["said"].as_str().unwrap_or_default();
    assert!(said.contains("answer to: "), "{said}");
}

/// A step that asks a session kept across flows waits while another flow
/// asks it, a stop that session can be answered at included, and goes on
/// once that flow has gone on from its step.
#[test]
fn a_step_waits_its_turn_at_a_session_kept_across_flows() {
    let flow = reviewed_by_owner();
    // The first review asks; every turn else is as the flows hope.
    let decides = |body: &Value, before: usize| match before {
        1 => ("asks", 0.9),
        _ => passing(body, before),
    };
    let opened = open_routed(Kept::InProject, &flow, ONE_ROUTE, decides);
    opened.declare(OWNER);
    let first = opened.started("add a flag");
    opened.until_doing(first, "stopped");
    let second = opened.started("add another");
    let (hosted, _) = opened.until_said(
        second,
        "waits for the session `owner`, which another flow asks",
    );
    assert_eq!((hosted.state.as_str(), hosted.attention), ("review", None));
    // (It has not been asked: the owner has the first flow's review only.)
    assert_eq!(opened.asked.lock().unwrap().len(), 3);

    let owner = opened.session_of(first, "owner");
    let answer = opened.open_session(&first.as_uuid().to_string(), None);
    std::assert_matches!(answer, EnvelopeBody::Answered { ref text } if text == "owner", "{answer:?}");
    let answer = opened.run("agent", "send", &[&owner, "it is fine"]);
    std::assert_matches!(answer, EnvelopeBody::Answered { .. }, "{answer:?}");
    opened.until_doing(first, "finished");
    opened.until_doing(second, "finished");
    assert_eq!(opened.session_of(second, "owner"), owner);
}

/// A flow given up asks its session kept across flows no more: the step
/// that waited for it goes on, and the session is not ended.
#[test]
fn a_flow_given_up_lets_the_next_ask_the_session_kept() {
    let flow = reviewed_by_owner();
    let decides = |body: &Value, before: usize| match before {
        1 => ("asks", 0.9),
        _ => passing(body, before),
    };
    let opened = open_routed(Kept::InProject, &flow, ONE_ROUTE, decides);
    opened.declare(OWNER);
    let first = opened.started("add a flag");
    opened.until_doing(first, "stopped");
    let owner = opened.session_of(first, "owner");
    let second = opened.started("add another");
    opened.until_said(second, "waits for the session `owner`");
    opened.shell.terminate_hosted(first);
    opened.until_doing(second, "finished");
    assert_eq!(opened.session_of(second, "owner"), owner);
    opened.until("the writers ended", || opened.closed() == 2);
    let closed = opened.closed_sessions();
    assert!(!closed.contains(&owner), "{closed}");
}

/// A session kept across flows that its person ended is started anew by
/// the next step that asks it.
#[test]
fn a_session_kept_that_ended_is_started_anew() {
    let flow = reviewed_by_owner();
    let decides = |body: &Value, before: usize| match before {
        1 => ("asks", 0.9),
        _ => passing(body, before),
    };
    let opened = open_routed(Kept::InProject, &flow, ONE_ROUTE, decides);
    opened.declare(OWNER);
    let first = opened.started("add a flag");
    opened.until_doing(first, "stopped");
    let owner = opened.session_of(first, "owner");
    // Its person opens it, and ends it: the flow that asked it fails.
    opened.open_session(&first.as_uuid().to_string(), None);
    opened.until("the session's pane", || opened.shows(&owner));
    let held = SessionId::from_uuid(uuid::Uuid::parse_str(&owner).unwrap());
    opened.shell.terminate_hosted(held);
    opened.until_said(first, "the session `owner` ended");

    let second = opened.started("add another");
    opened.until_doing(second, "finished");
    assert_ne!(opened.session_of(second, "owner"), owner);
}

/// What another flow asked a session kept across flows is no answer to a
/// flow that comes back to it and stops, having run its step as often as
/// it may: the next message is.
#[test]
fn another_flows_turn_answers_no_stop() {
    let flow = reviewed_by_owner().replace(
        "prompt = \"Review the change.\"",
        "prompt = \"Review the change.\"\nmax = 1",
    );
    // The first flow's review finds something, and its writer asks. The
    // second flow is carried out meanwhile.
    let decides = |body: &Value, before: usize| match before {
        1 => ("findings", 0.9),
        2 => ("asks", 0.9),
        _ => passing(body, before),
    };
    let opened = open_routed(Kept::InProject, &flow, ONE_ROUTE, decides);
    opened.declare(OWNER);
    let first = opened.started("add a flag");
    opened.until_doing(first, "stopped");
    let second = opened.started("add another");
    opened.until_doing(second, "finished");
    let writer = opened.session_of(first, "writer");
    let answer = opened.run("agent", "send", &[&writer, "go on"]);
    std::assert_matches!(answer, EnvelopeBody::Answered { .. }, "{answer:?}");
    let (hosted, _) = opened.until_said(first, "as many times as it may be");
    opened.until("what it was asked counted", || {
        (opened.log(first).iter()).any(|record| record["record"] == "counted")
    });
    assert_eq!(hosted.state, "stopped");
    assert_eq!(opened.asked.lock().unwrap().len(), 6);

    let owner = opened.session_of(first, "owner");
    let answer = opened.run("agent", "send", &[&owner, "it is fine"]);
    std::assert_matches!(answer, EnvelopeBody::Answered { .. }, "{answer:?}");
    opened.until_doing(first, "finished");
    let log = opened.log(first);
    let ended = (log.iter().rev()).find(|record| record["record"] == "ended");
    assert_eq!(ended.unwrap()["answer"], "it is fine");
}

/// A step asks a session kept across flows once the turn its person has
/// with it has ended.
#[test]
fn a_step_waits_for_the_turn_under_way_at_a_session() {
    let flow = reviewed_by_owner();
    let opened = open_routed(Kept::InProject, &flow, ONE_ROUTE, passing);
    opened.declare(OWNER);
    let first = opened.started("add a flag");
    opened.until_doing(first, "finished");
    let owner = opened.session_of(first, "owner");
    // The turn waits for an approval.
    let answer = opened.run("agent", "send", &[&owner, "ask"]);
    std::assert_matches!(answer, EnvelopeBody::Answered { .. }, "{answer:?}");
    opened.until("the person's turn", || opened.prompted("ask"));
    let second = opened.started("add another");
    opened.until_said(second, "its session waits for an approval");
    assert!(!opened.prompted(&format!("(flow {} review #1)", second.as_uuid())));

    let answer = opened.run("agent", "approve", &[&owner, "call-1000"]);
    std::assert_matches!(answer, EnvelopeBody::Answered { .. }, "{answer:?}");
    opened.until_doing(second, "finished");
}

/// A session kept across flows that cannot be asked for now is not taken
/// for gone: the step fails, and the next flow asks for it again.
#[test]
fn a_session_kept_that_is_not_to_be_had_now_is_kept() {
    let flow = reviewed_by_owner();
    let opened = open_routed(Kept::InProject, &flow, ONE_ROUTE, passing);
    opened.declare(OWNER);
    let owner = uuid::Uuid::new_v4().to_string();
    let entry = json!([{
        "directory": opened.project(), "name": "owner", "session": owner, "asking": null,
    }]);
    let file = opened.scratch.join("data/horizon/flows/kept.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, entry.to_string()).unwrap();
    let unlisted = opened.scratch.join("unlisted");
    std::fs::write(&unlisted, "").unwrap();

    let first = opened.started("add a flag");
    let (hosted, detail) = opened.until_doing(first, "stopped");
    assert_eq!(hosted.attention, Some(Attention::Failed));
    let detail = detail.unwrap_or_default();
    assert!(detail.contains("no list now"), "{detail}");
    let kept = || {
        let text = std::fs::read_to_string(&file).unwrap();
        let kept: Value = serde_json::from_str(&text).unwrap();
        kept[0]["session"].as_str().unwrap_or_default().to_string()
    };
    assert_eq!(kept(), owner);

    // Every agent asked, and none having it, it is started anew.
    std::fs::remove_file(&unlisted).unwrap();
    let second = opened.started("add another");
    opened.until_doing(second, "finished");
    assert_eq!(kept(), opened.session_of(second, "owner"));
    assert_ne!(kept(), owner);
}

/// What keeps the sessions kept across flows, where it cannot be read, is
/// not written over: the step fails, and says which file it is.
#[test]
fn what_keeps_the_sessions_is_not_written_over_unread() {
    let flow = reviewed_by_owner();
    let opened = open_routed(Kept::InProject, &flow, ONE_ROUTE, passing);
    opened.declare(OWNER);
    let file = opened.scratch.join("data/horizon/flows/kept.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "[{\"directory\":").unwrap();
    let session = opened.started("add a flag");
    let (hosted, detail) = opened.until_doing(session, "stopped");
    assert_eq!(hosted.attention, Some(Attention::Failed));
    let detail = detail.unwrap_or_default();
    assert!(detail.contains("kept.json"), "{detail}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "[{\"directory\":");
}

/// A flow whose step asks a session that is neither its own nor declared,
/// or one declared with no route, is not started.
#[test]
fn a_flow_of_a_session_not_kept_as_it_is_to_be_is_not_started() {
    let flow = reviewed_by_owner();
    let opened = open_routed(Kept::InProject, &flow, ONE_ROUTE, passing);
    let refused = |opened: &Opened| {
        let answer = opened.start("add a flag");
        let EnvelopeBody::Error(error) = &answer else {
            panic!("{answer:?}");
        };
        format!("{error:?}")
    };
    let said = refused(&opened);
    assert!(
        said.contains("`review` asks `owner`, which is no session of the flow's, and none kept"),
        "{said}"
    );
    opened.declare("[owner]\nrole = \"Owns the domain.\"\n");
    let said = refused(&opened);
    assert!(
        said.contains("the session `owner`, kept across flows, names no route"),
        "{said}"
    );
    opened.declare("[owner]\nrole = \"Owns the domain.\"\nroute = \"cheap\"\n");
    let said = refused(&opened);
    assert!(said.contains("`owner` names the route `cheap`"), "{said}");
    assert!(opened.asked.lock().unwrap().is_empty());
}

impl Opened {
    /// The requests the agents were asked as `method`, in order: each
    /// one's parameters.
    fn requests(&self, method: &str) -> Vec<Value> {
        let requests = std::fs::read_to_string(self.scratch.join("requests.jsonl"));
        (requests.unwrap_or_default().lines())
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|request| request["method"] == method)
            .map(|request| request["params"].clone())
            .collect()
    }

    /// The prompts that told a session its role, in order.
    fn told_roles(&self) -> Vec<String> {
        (self.requests("session/prompt").iter())
            .filter_map(|asked| asked["prompt"][0]["text"].as_str())
            .filter(|text| text.starts_with("Your role in this session:\n\n"))
            .map(str::to_string)
            .collect()
    }

    /// A session of `agent` started as a person starts one, asked
    /// `prompt`: the workspace's id of it, and the token its MCP servers
    /// were given.
    fn upstream(&self, agent: &[&str], prompt: &str) -> (SessionId, String) {
        assert!(self.requests("session/new").is_empty());
        let answer = self.answered(
            "new",
            json!({
                "plugin": "agent", "arguments": agent, "named": { "prompt": prompt },
                "directory": self.project(), "activate": true,
            }),
        );
        let EnvelopeBody::Ok {
            session_id: Some(id),
        } = answer
        else {
            panic!("{answer:?}");
        };
        let asked = self.requests("session/new");
        let args = &asked[0]["mcpServers"][0]["args"];
        let token = args[1].as_str().expect("a token").to_string();
        assert!(!token.contains('{'), "{token}");
        let id = SessionId::from_uuid(uuid::Uuid::parse_str(&id).unwrap());
        (id, token)
    }

    /// The flow `reviewed` started as the MCP tool starts it for the
    /// session `token` is of.
    fn started_by(&self, token: &str) -> SessionId {
        let named = json!({ "prompt": "add a flag", "token": token });
        let answer = self.answered("new", self.new_flow(&["reviewed"], named));
        let EnvelopeBody::Ok {
            session_id: Some(id),
        } = answer
        else {
            panic!("{answer:?}");
        };
        SessionId::from_uuid(uuid::Uuid::parse_str(&id).unwrap())
    }

    /// What sessions were told of flows they started, in order.
    fn told(&self) -> Vec<String> {
        (self.requests("session/prompt").iter())
            .filter_map(|params| params["prompt"][0]["text"].as_str().map(str::to_string))
            .filter(|text| text.starts_with("This message is from a flow"))
            .collect()
    }

    /// The notices the log of the flow `session` says its session that
    /// started it was told of, in order.
    fn told_notices(&self, session: SessionId) -> Vec<Value> {
        (self.log(session).iter())
            .filter(|record| record["record"] == "told")
            .map(|record| record["notice"].clone())
            .collect()
    }

    /// How the flow `flow` stands, as the MCP tool is answered.
    fn status(&self, flow: &str) -> Value {
        let answer = self.run("flows", "flow-status", &[flow]);
        let EnvelopeBody::Answered { text } = &answer else {
            panic!("{answer:?}");
        };
        serde_json::from_str(text).expect("JSON")
    }
}

/// The first turn asks; every one after is as the flow hopes.
fn asking_first(body: &Value, _before: usize) -> (&'static str, f64) {
    let said = body["state"]["said"].as_str().unwrap_or_default();
    match (picks(body), said.contains("Write the change.")) {
        (true, _) => ("everyday", 0.9),
        // (The answer says what was asked, which is the step's prompt
        // until the session is answered.)
        (false, true) if body["state"]["step"] == "Write the change." => ("asks", 0.9),
        _ => passing(body, 0),
    }
}

/// The agent's session that started a flow is told where it stops, and
/// answers it; and is told that it has finished.
#[test]
fn the_session_that_started_a_flow_is_told_and_answers() {
    let opened = open(Kept::InProject, REVIEWED, asking_first);
    let (_, token) = opened.upstream(&[], "hello");
    let session = opened.started_by(&token);
    let flow = session.as_uuid().to_string();
    opened.until("told of the stop", || opened.told().len() == 1);
    let told = opened.told().remove(0);
    for part in [
        "No person wrote it",
        "stopped at the step `write`: its session stopped to ask.",
        "What its session said last:\n\nanswer to: ",
        "`flow_answer`",
        &format!("(flow {flow} notice #1)"),
    ] {
        assert!(told.contains(part), "{part}: {told}");
    }

    let status = opened.status(&flow);
    assert_eq!(status["finished"], false);
    assert_eq!(status["steps"][0]["step"], "write");
    assert_eq!(status["steps"][0]["state"], "stopped");
    assert_eq!(status["steps"][0]["why"], "its session stopped to ask");

    // Only a step the flow stopped at is answered.
    let refused = opened.run("flows", "answer-flow", &[&flow, "review", "go on"]);
    std::assert_matches!(refused, EnvelopeBody::Error(_), "{refused:?}");
    let answer = opened.run("flows", "answer-flow", &[&flow, "write", "on main"]);
    std::assert_matches!(answer, EnvelopeBody::Answered { .. }, "{answer:?}");
    opened.until_doing(session, "finished");
    opened.until("told of the end", || opened.told().len() == 2);
    let told = opened.told().remove(1);
    assert!(told.contains("has finished."), "{told}");
    assert!(!told.contains("flow_answer"), "{told}");
    assert_eq!(opened.status(&flow)["finished"], true);
    // (The log keeps each notice once the session has been told it.)
    opened.until("the told notices kept", || {
        opened.told_notices(session).len() == 2
    });
    let notices = opened.told_notices(session);
    assert_eq!(notices, [1, 2]);

    // A token no session's servers were given starts nothing.
    let named = json!({ "prompt": "add a flag", "token": "none's" });
    let answer = opened.answered("new", opened.new_flow(&["reviewed"], named));
    std::assert_matches!(answer, EnvelopeBody::Error(_), "{answer:?}");
}

/// A session is told of its flow between its turns, not during one.
#[test]
fn the_session_that_started_a_flow_is_told_once_its_turn_has_ended() {
    let opened = open_routed(Kept::InProject, REVIEWED, ROUTES, asking_first);
    // (Of an agent of its own: its turn waits for an approval while the
    // flow's sessions have theirs.)
    let (upstream, token) = opened.upstream(&["other"], "ask");
    let session = opened.started_by(&token);
    opened.until_doing(session, "stopped");
    opened.status(&session.as_uuid().to_string());
    opened.settle();
    assert_eq!(opened.told(), Vec::<String>::new());

    let upstream = upstream.as_uuid().to_string();
    let answer = opened.run("agent", "approve", &[&upstream, "call-1000"]);
    std::assert_matches!(answer, EnvelopeBody::Answered { .. }, "{answer:?}");
    opened.until("told of the stop", || opened.told().len() == 1);
}

/// A session that ended is told nothing more, and the flow goes on
/// without it.
#[test]
fn a_flow_goes_on_without_the_session_that_started_it() {
    let opened = open(Kept::InProject, REVIEWED, asking_first);
    let (upstream, token) = opened.upstream(&[], "hello");
    let session = opened.started_by(&token);
    opened.until("told of the stop", || opened.told().len() == 1);
    let answer = opened.answered(
        "terminate-session",
        json!({ "session_id": upstream.as_uuid().to_string() }),
    );
    std::assert_matches!(answer, EnvelopeBody::Ok { .. }, "{answer:?}");
    opened.until("its end", || {
        (opened.log(session).iter()).any(|record| record["record"] == "upstream_ended")
    });
    let flow = session.as_uuid().to_string();
    opened.run("flows", "answer-flow", &[&flow, "write", "on main"]);
    opened.until_doing(session, "finished");
    opened.settle();
    assert_eq!(opened.told().len(), 1);
    assert!(opened.requests("session/resume").is_empty());
}

/// A step whose session waits for a person's approval tells the session
/// that started the flow once, so that it knows why nothing moves; the
/// flow goes on once the approval is given, and the end is told.
#[test]
fn a_flow_tells_the_session_that_started_it_that_a_step_waits_for_an_approval() {
    let asks = REVIEWED.replace("prompt = \"Write the change.\"", "prompt = \"ask\"");
    let opened = open(Kept::InProject, &asks, passing);
    let (_, token) = opened.upstream(&[], "hello");
    let session = opened.started_by(&token);
    let flow = session.as_uuid().to_string();
    opened.until("told of the approval waited for", || {
        opened.told().len() == 1
    });
    let told = opened.told().remove(0);
    for part in [
        "No person wrote it",
        "is waiting at the step `write`: its session waits for a person's approval",
        "`flow_status` tells how the flow stands.",
        &format!("(flow {flow} notice #1)"),
    ] {
        assert!(told.contains(part), "{part}: {told}");
    }
    assert!(!told.contains("flow_answer"), "{told}");
    opened.until("the waiting noted", || {
        (opened.log(session).iter()).any(|record| record["record"] == "waiting")
    });
    opened.until("the notice kept", || opened.told_notices(session) == [1]);
    // (Letting go of the flow and keeping it again does not tell it again.)
    opened.shell.let_go_of_hosted(session);
    opened.until("let go of", || !opened.shell.keeps_hosted(session));
    opened.shell.keep_hosted("flows", session);
    opened.until("kept again", || opened.shell.keeps_hosted(session));
    opened.until_summary(session, "the approval asked for again", |hosted, _| {
        hosted.attention.is_some()
    });
    opened.settle();
    assert_eq!(opened.told().len(), 1, "{:?}", opened.told());
    // Approved, the flow goes on and finishes, and the end is told.
    let writer = opened.session_of(session, "writer");
    let answer = opened.run("agent", "approve", &[&writer, "call-1000"]);
    std::assert_matches!(answer, EnvelopeBody::Answered { .. }, "{answer:?}");
    opened.until_doing(session, "finished");
    opened.until("told of the end", || opened.told().len() == 2);
    let told = opened.told().remove(1);
    assert!(told.contains("has finished."), "{told}");
}

/// A flow under way whose session the workspace ends is recorded stopped
/// with why, and the session that started it is told, instead of vanishing.
#[test]
fn a_flow_ended_by_its_session_is_recorded_stopped_and_told() {
    let asks = REVIEWED.replace("prompt = \"Write the change.\"", "prompt = \"ask\"");
    let opened = open(Kept::InProject, &asks, passing);
    let (_, token) = opened.upstream(&[], "hello");
    let session = opened.started_by(&token);
    let flow = session.as_uuid().to_string();
    opened.until_summary(session, "the approval asked for", |hosted, _| {
        hosted.attention.is_some()
    });
    opened.until("told of the approval", || opened.told().len() == 1);
    let _ = opened.told().remove(0);
    opened.until("the notice kept", || opened.told_notices(session) == [1]);
    opened.shell.terminate_hosted(session);
    opened.until("let go of", || !opened.shell.keeps_hosted(session));
    opened.until("told of the stop", || opened.told().len() == 2);
    let told = opened.told().remove(1);
    for part in [
        "stopped at the step `write`: the flow's session was ended",
        "It cannot be answered",
        &format!("(flow {flow} notice #2)"),
    ] {
        assert!(told.contains(part), "{part}: {told}");
    }
    opened.until("the stop kept", || {
        (opened.log(session).iter()).any(|record| record["record"] == "stopped")
    });
    let status = opened.status(&flow);
    assert_eq!(status["steps"][0]["state"], "failed", "{status}");
    assert_eq!(
        status["steps"][0]["why"], "the flow's session was ended",
        "{status}"
    );
}

/// A flow under way in its log that nothing carries out (as when Horizon
/// ended and the flow's session did not come back) is recorded stopped and
/// the session that started it is told the next time it is asked of,
/// instead of vanishing.
#[test]
fn a_flow_nothing_carries_out_is_recorded_stopped_and_told() {
    let opened = open(Kept::InProject, REVIEWED, passing);
    let (upstream, _) = opened.upstream(&[], "hello");
    let flow = SessionId::new();
    let mut started = opened.start_of(REVIEWED);
    started["upstream"] = json!(upstream.as_uuid().to_string());
    let records = [
        started,
        json!({ "record": "prompted", "step": "write" }),
        json!({
            "record": "session", "name": "writer",
            "id": uuid::Uuid::new_v4().to_string(),
        }),
    ];
    let log: String = records.iter().map(|record| format!("{record}\n")).collect();
    opened.write_log(flow, log.as_bytes());
    let flow = flow.as_uuid().to_string();
    let status = opened.status(&flow);
    assert_eq!(status["steps"][0]["step"], "write");
    assert_eq!(status["steps"][0]["state"], "failed", "{status}");
    let why = status["steps"][0]["why"].as_str().unwrap_or_default();
    assert!(why.contains("not being carried out"), "{why}");
    opened.until("told of the stop", || opened.told().len() == 1);
    let told = opened.told().remove(0);
    for part in [
        "stopped at the step `write`: the flow is not being carried out",
        "It cannot be answered",
    ] {
        assert!(told.contains(part), "{part}: {told}");
    }
    // (Asked again, it is stopped already: nothing more is recorded or told.)
    let again = opened.status(&flow);
    assert_eq!(again["steps"][0]["state"], "failed", "{again}");
    opened.settle();
    assert_eq!(opened.told().len(), 1, "{:?}", opened.told());
    let stops = (opened
        .log(SessionId::from_uuid(uuid::Uuid::parse_str(&flow).unwrap()))
        .into_iter())
    .filter(|record| record["record"] == "stopped")
    .count();
    assert_eq!(stops, 1);
}

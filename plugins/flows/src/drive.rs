//! What carries a flow out (`docs/task-workflow-design.md`, "進め方"): it
//! does what the flow says is next, and keeps what came of it as the
//! flow's next record, until the flow stops or ends.
//!
//! - A step's prompt is asked of its session, one of the agent
//!   extension's (`horizon-ext:agent/sessions`), started the first time a
//!   step asks it. The first it is asked has its role before it.
//! - How a turn ended is told by a decision model: a System One `choice`
//!   among the step's outcomes, sent through the credentials extension
//!   (`horizon-ext:credentials/http`), which puts the key on it.
//!
//! - Where the settings have routes (`[extension.flows.routes]`), a
//!   session is started by one of them, its agent and its options: the
//!   one its definition names, else the one the decision model picks for
//!   what the session is asked first, else the first.
//!
//! - A session a step asks that is none of the flow's own is one kept
//!   across flows (`kept`): the same session for every flow of the
//!   repository, asked by one at a time, and not ended with the flow.
//!
//! - A flow that stopped where its session can be answered goes on once
//!   it has been: what the session does from the next message it is sent,
//!   whoever sends it, is told as the step's. The session is answered in
//!   its own pane ([`open`]), and so is an approval it waits for
//!   meanwhile.
//!
//! - Steps a step started side by side are carried out at once, each of
//!   its own session; one that stopped leaves the others under way.
//!
//! It is started again from the flow's log when the flow is resumed: a
//! prompt already in its session is not sent twice, and a turn that ended
//! meanwhile is read from what the session has.

use std::cell::RefCell;
use std::collections::HashSet;
use std::future::Future;
use std::pin::{Pin, pin};
use std::rc::Rc;
use std::task::{Poll, Waker};

use horizon_flow::{By, Declared, Definition, Do, Question, Record, Routed, Why};
use horizon_session_model::turn;
use horizon_ui::guest::bindings::horizon::ui::{session_control, settings};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::flows::horizon_ext::agent::sessions::{self, Session, SessionStart};
use crate::flows::horizon_ext::credentials::http;
use crate::kept;
use crate::running::Running;

/// The extension's settings (`[extension.flows]`).
#[derive(Deserialize)]
struct Settings {
    decision: Option<Decision>,
    #[serde(default)]
    routes: Vec<Route>,
}

/// An agent and the options a session of it is started with
/// (`[[extension.flows.routes]]`).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Route {
    name: String,
    /// The work it suits: what it is picked by.
    suits: String,
    /// The agent, by the name the agent extension's settings give it.
    /// None: the default one.
    agent: Option<String>,
    /// The agent's config options set once the session is started, by
    /// their ids, in the order they are written in.
    #[serde(default, deserialize_with = "in_order")]
    options: Vec<(String, String)>,
}

/// A table of strings, in the order it is written in.
fn in_order<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Vec<(String, String)>, D::Error> {
    struct InOrder;
    impl<'de> serde::de::Visitor<'de> for InOrder {
        type Value = Vec<(String, String)>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            formatter.write_str("a table of strings")
        }

        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut map: A,
        ) -> Result<Self::Value, A::Error> {
            let mut all = Vec::new();
            while let Some(entry) = map.next_entry()? {
                all.push(entry);
            }
            Ok(all)
        }
    }
    from.deserialize_map(InOrder)
}

/// The decision model that tells how a turn ended
/// (`[extension.flows.decision]`).
#[derive(Deserialize)]
pub struct Decision {
    /// Where it is asked: `v1/systemone` under this.
    host: String,
    model: String,
    /// How sure an answer is to be for the flow to go on by it.
    #[serde(default = "sure")]
    confidence: f64,
}

/// (As sure as `rad-agent` asks its turn's continuation to be; neither
/// is calibrated.)
fn sure() -> f64 {
    0.8
}

/// The settings as they are now.
fn settings() -> Result<Settings, String> {
    let (now, _) = settings::settings();
    serde_json::from_str(&now).map_err(|error| format!("[extension.flows]: {error}"))
}

/// The decision model as the settings have it now.
pub fn decision() -> Result<Decision, String> {
    (settings()?.decision).ok_or_else(|| {
        "no decision model: [extension.flows.decision] has no `host` and `model`".to_string()
    })
}

/// What keeps `definition`'s sessions, and those kept across flows its
/// steps ask (`kept`), from being started by the routes they name, said
/// before the flow is started. One kept across flows is to name one.
pub fn check_routes(definition: &Definition, kept: &Declared) -> Result<(), String> {
    let routes = settings()?.routes;
    let unnamed = (kept.iter())
        .filter(|(_, session)| session.route.is_none())
        .map(|(name, _)| {
            format!("the session `{name}`, kept across flows, names no route (`route`)")
        });
    let wrong: Vec<String> = (definition.sessions.iter().chain(kept))
        .filter_map(|(name, session)| Some((name, session.route.as_ref()?)))
        .filter(|(_, route)| !routes.iter().any(|known| known.name == **route))
        .map(|(name, route)| {
            format!(
                "the session `{name}` names the route `{route}`, which the settings do not have"
            )
        })
        .chain(unnamed)
        .collect();
    match wrong.is_empty() {
        true => Ok(()),
        false => Err(wrong.join("; ")),
    }
}

/// The route the flow's session `name` is started by, of `routes`, which
/// has one at least: the one its definition names, the only one, or the
/// one the decision model picks for `prompt`, the first the session is
/// asked; the first where none is picked.
async fn routed<'a>(
    running: &Running,
    name: &str,
    prompt: &str,
    routes: &'a [Route],
) -> Result<(&'a Route, Routed), String> {
    let (named, role) = {
        let flow = running.flow.borrow();
        let session = flow.written(name);
        (session.route.clone(), session.role.clone())
    };
    let by = |route: &'a Route, by, why| {
        let routed = Routed {
            name: route.name.clone(),
            by,
            why,
        };
        Ok((route, routed))
    };
    if let Some(named) = named {
        let route = (routes.iter().find(|route| route.name == named)).ok_or_else(|| {
            format!(
                "the session `{name}` names the route `{named}`, which the settings do not have"
            )
        })?;
        return by(route, By::Definition, None);
    }
    if let [only] = routes {
        return by(only, By::Only, None);
    }
    let question = Question {
        instructions: "A session is about to be started and asked to do some work. Pick the \
                       route that suits the work best."
            .to_string(),
        state: json!({ "role": role, "asked": prompt }),
        criteria: (routes.iter())
            .map(|route| (route.name.clone(), route.suits.clone()))
            .collect(),
    };
    let unpicked = match decide(&question).await {
        Ok((picked, sure, threshold)) => match routes.iter().find(|route| route.name == picked) {
            Some(route) if sure >= threshold => return by(route, By::Picked, None),
            Some(_) => format!(
                "the decision model was not sure of `{picked}` ({sure:.2}, under {threshold:.2})"
            ),
            None => format!("the decision model named `{picked}`, which is no route"),
        },
        Err(error) => error,
    };
    by(&routes[0], By::First, Some(unpicked))
}

/// Carries `running` out until it stops or ends.
pub async fn carry(running: Rc<Running>) {
    // What is being done at the steps the flow is at, by their names.
    let mut under_way: Vec<(String, Doing)> = Vec::new();
    loop {
        let next = running.flow.borrow().next();
        // (What was being done at a step nothing is to be done at any
        // more is given up.)
        under_way.retain(|(step, _)| next.iter().any(|(at, _)| at == step));
        let mut noted = false;
        for (step, next) in next {
            if under_way.iter().any(|(at, _)| *at == step) {
                continue;
            }
            match next {
                Do::Note(record) => {
                    running.note(record);
                    noted = true;
                }
                next => {
                    let doing = Box::pin(done(running.clone(), step.clone(), next));
                    under_way.push((step, doing));
                }
            }
        }
        if noted {
            continue;
        }
        if under_way.is_empty() {
            break;
        }
        let record = first(&mut under_way).await;
        running.note(record);
    }
    // The sessions of a flow that has finished end with it: those that
    // have not where it is carried on from its log, too.
    if running.flow.borrow().finished() {
        end_sessions(&running).await;
    }
}

/// What is being done at a step: the record of what came of it.
type Doing = Pin<Box<dyn Future<Output = Record>>>;

/// What the first of `under_way` to be done came to, which is `under_way`'s
/// no more. (Each is asked whenever any could have gone on: what wakes
/// one is not told apart from what wakes another.)
async fn first(under_way: &mut Vec<(String, Doing)>) -> Record {
    std::future::poll_fn(|context| {
        for at in 0..under_way.len() {
            if let Poll::Ready(record) = under_way[at].1.as_mut().poll(context) {
                drop(under_way.swap_remove(at));
                return Poll::Ready(record);
            }
        }
        Poll::Pending
    })
    .await
}

/// Does `next` at `step`: the record of what came of it.
async fn done(running: Rc<Running>, step: String, next: Do) -> Record {
    let came = match next {
        Do::Note(record) => return record,
        Do::Ask {
            session,
            marker,
            prompt,
        } => (ask(&running, &step, &session, &marker, &prompt).await).map(|turn| Record::Ended {
            step: step.clone(),
            said: turn.said,
            users: turn.users,
            answer: None,
            error: turn.error,
        }),
        Do::Count { session, marker } => {
            (counted(&running, &step, &session, &marker).await).map(|users| Record::Counted {
                step: step.clone(),
                users,
            })
        }
        Do::Hear {
            session,
            marker,
            nth,
        } => (heard(&running, &step, &session, &marker, nth).await)
            .map(|()| Record::Answered { step: step.clone() }),
        Do::Await {
            session,
            marker,
            nth,
        } => (answered(&running, &step, &session, &marker, nth).await).map(|turn| Record::Ended {
            step: step.clone(),
            said: turn.said,
            users: turn.users,
            answer: Some(turn.asked),
            error: turn.error,
        }),
        Do::Decide(question) => (decide(&question).await).map(|(outcome, sure, threshold)| {
            (running.flow.borrow()).decided(&step, &outcome, sure, threshold)
        }),
    };
    came.unwrap_or_else(|error| Record::Stopped {
        step,
        why: Why::Failed { error },
    })
}

/// Ends the flow's own sessions that have not ended: those it holds, and
/// the others by their ids.
pub async fn end_sessions(running: &Running) {
    let open = running.flow.borrow().open();
    for (name, id) in open {
        let held = running.sessions.borrow().get(&name).cloned();
        let session = match held {
            Some(session) => Ok(Some(session)),
            None => (sessions::resume(id).await).map(|session| session.map(Rc::new)),
        };
        match session {
            Ok(Some(session)) => end(running, &name, &session).await,
            // (It is nowhere any more.)
            Ok(None) => running.note(Record::Closed { name }),
            Err(error) => eprintln!("flows: the session `{name}` was not ended: {error}"),
        }
    }
}

/// Ends `session`, the flow's own `name`.
async fn end(running: &Running, name: &str, session: &Session) {
    session.cancel();
    session.terminate().await;
    if kept::over(session) {
        running.note(Record::Closed {
            name: name.to_string(),
        });
    }
}

/// A session on its way: what asked for it may be given up before it has
/// come, and it is ended then, as nobody's.
#[derive(Default)]
struct Coming {
    came: RefCell<Option<Result<Session, String>>>,
    waits: RefCell<Option<Waker>>,
}

impl Drop for Coming {
    fn drop(&mut self) {
        if let Some(Ok(session)) = self.came.take() {
            horizon_ui::guest::job(async move { session.terminate().await });
        }
    }
}

/// The session `start` starts.
async fn started(start: SessionStart) -> Result<Session, String> {
    let coming = Rc::new(Coming::default());
    let given = coming.clone();
    horizon_ui::guest::job(async move {
        let came = sessions::start(start).await;
        *given.came.borrow_mut() = Some(came);
        if let Some(waits) = given.waits.take() {
            waits.wake();
        }
    });
    std::future::poll_fn(|context| match coming.came.take() {
        Some(came) => Poll::Ready(came),
        None => {
            *coming.waits.borrow_mut() = Some(context.waker().clone());
            Poll::Pending
        }
    })
    .await
}

/// Starts a session for the flow's `name`, to work in `directory`: of the
/// agent of a route where the settings have any ([`routed`]: `prompt` is
/// the first it is asked).
async fn start(
    running: &Running,
    name: &str,
    directory: &str,
    prompt: &str,
) -> Result<(Session, Option<Routed>), String> {
    let routes = settings()?.routes;
    let route = match routes.is_empty() {
        true => None,
        false => Some(routed(running, name, prompt, &routes).await?),
    };
    let session = started(SessionStart {
        agent: route.as_ref().and_then(|(route, _)| route.agent.clone()),
        directory: directory.to_string(),
        read_only_tools: false,
    })
    .await?;
    Ok((session, route.map(|(_, routed)| routed)))
}

/// Sets the options of the route the flow's session `name` is of: before
/// it is asked anything, so that one the flow was given up at, or Horizon
/// ended at, between its start and this has them too. A session one is
/// refused of is not to be asked: it is ended.
async fn fit(running: &Running, name: &str, session: &Session) -> Result<(), String> {
    let (named, keeps) = {
        let flow = running.flow.borrow();
        let written = flow.written(name).route.clone();
        let by = || flow.route(name).map(|route| route.name.clone());
        (written.or_else(by), flow.keeps(name))
    };
    let Some(named) = named else {
        return Ok(());
    };
    let routes = settings()?.routes;
    let route = (routes.iter().find(|route| route.name == named)).ok_or_else(|| {
        format!("the session `{name}` is of the route `{named}`, which the settings do not have")
    })?;
    for (option, value) in &route.options {
        if let Err(error) = session.set_option(option.clone(), value.clone()).await {
            match keeps {
                true => session.terminate().await,
                false => end(running, name, session).await,
            }
            return Err(format!(
                "the route `{named}` sets `{option}` to `{value}`, which the agent refused: \
                 {error}"
            ));
        }
    }
    Ok(())
}

/// Why a session the flow stopped at cannot be answered.
fn gone(name: &str) -> String {
    format!("the session `{name}`, which is to be answered, is no more")
}

/// The flow's own session `name`: the one started for it, else a new one,
/// to be asked `prompt` first; with no `prompt`, none is started.
async fn session_of(
    running: &Running,
    name: &str,
    prompt: Option<&str>,
) -> Result<Session, String> {
    let known = running.flow.borrow().session(name).map(str::to_string);
    if let Some(id) = known {
        return (sessions::resume(id).await?)
            .ok_or_else(|| format!("the session `{name}` is no more"));
    }
    let prompt = prompt.ok_or_else(|| gone(name))?;
    let directory = running.flow.borrow().directory().to_string();
    let (session, route) = start(running, name, &directory, prompt).await?;
    running.note(Record::Session {
        name: name.to_string(),
        id: session.id(),
        route,
    });
    Ok(session)
}

/// The session kept across flows that the flow's steps ask as `name`,
/// once it is the flow's to ask at `step` ([`kept::turn`]): the one
/// there is, else a new one, in the flow's repository, to be asked
/// `prompt` first; with no `prompt`, none is started.
async fn kept_session(
    running: &Running,
    step: &str,
    name: &str,
    prompt: Option<&str>,
) -> Result<Rc<Session>, String> {
    let repository = crate::found::repository(running.flow.borrow().directory());
    let kept = kept::of(&repository, name)?;
    kept::turn(running, step, &kept).await;
    let (session, route) = match kept::session(&kept).await? {
        Some(session) => (session, None),
        None => {
            let prompt = prompt.ok_or_else(|| gone(name))?;
            let (session, route) = start(running, name, kept.directory(), prompt).await?;
            (kept::started(&kept, session), route)
        }
    };
    // (The flow's log says which session it asked, and by which route
    // where it is the one that started it.)
    let id = session.id();
    if running.flow.borrow().session(name) != Some(id.as_str()) {
        running.note(Record::Session {
            name: name.to_string(),
            id,
            route,
        });
    }
    Ok(session)
}

/// The session the flow's `step` asks as `name`: its own, held from here
/// for as long as the flow is kept, or the one kept across flows. Where
/// there is none yet, one is started, to be asked `prompt` first; with no
/// `prompt` (the session is to be answered), there is to be one.
async fn held(
    running: &Running,
    step: &str,
    name: &str,
    prompt: Option<&str>,
) -> Result<Rc<Session>, String> {
    if running.flow.borrow().keeps(name) {
        return kept_session(running, step, name, prompt).await;
    }
    let held = running.sessions.borrow().get(name).cloned();
    if let Some(session) = held {
        return Ok(session);
    }
    let session = Rc::new(session_of(running, name, prompt).await?);
    (running.sessions.borrow_mut()).insert(name.to_string(), session.clone());
    Ok(session)
}

/// The approvals the session of a step waits for, as its messages tell
/// of them: the flow says whether there is one (`Running::approving`).
struct Approvals<'a> {
    running: &'a Running,
    step: &'a str,
    /// The tool calls asked about and not answered.
    asked: HashSet<String>,
}

impl<'a> Approvals<'a> {
    fn new(running: &'a Running, step: &'a str) -> Self {
        Self {
            running,
            step,
            asked: HashSet::new(),
        }
    }

    fn take_in(&mut self, message: &Value) {
        match turn::approval(message) {
            Some(turn::Approval::Asked(asked)) => _ = self.asked.insert(asked),
            Some(turn::Approval::Answered(asked)) => _ = self.asked.remove(&asked),
            // (A turn that has ended waits for none.)
            None if message["params"]["update"]["state"] == "idle" => self.asked.clear(),
            None => {}
        }
        (self.running).set_approving(self.step, !self.asked.is_empty());
    }
}

impl Drop for Approvals<'_> {
    fn drop(&mut self) {
        self.running.set_approving(self.step, false);
    }
}

/// What a step's session has sent, read as it comes.
struct Heard<'a> {
    name: &'a str,
    seen: Vec<Value>,
    coming: wit_bindgen::StreamReader<String>,
    approvals: Approvals<'a>,
}

impl<'a> Heard<'a> {
    fn new(running: &'a Running, step: &'a str, name: &'a str, session: &Session) -> Self {
        let (past, coming) = session.messages();
        let seen: Vec<Value> = (past.iter())
            .filter_map(|message| serde_json::from_str(message).ok())
            .collect();
        let mut approvals = Approvals::new(running, step);
        for message in &seen {
            approvals.take_in(message);
        }
        Self {
            name,
            seen,
            coming,
            approvals,
        }
    }

    /// Reads on until the session says what state it is in, which is what
    /// can end a turn.
    async fn on(&mut self) -> Result<(), String> {
        loop {
            self.one().await?;
            if (self.seen.last()).is_some_and(|message| turn::rests(message).is_some()) {
                return Ok(());
            }
        }
    }

    /// Reads the next message the session sends.
    async fn one(&mut self) -> Result<(), String> {
        loop {
            let Some(message) = self.coming.next().await else {
                return Err(format!(
                    "the session `{}` was let go of before its turn ended",
                    self.name
                ));
            };
            let Ok(message) = serde_json::from_str::<Value>(&message) else {
                continue;
            };
            if ended(&message) {
                return Err(format!(
                    "the session `{}` ended before its turn did",
                    self.name
                ));
            }
            self.approvals.take_in(&message);
            self.seen.push(message);
            return Ok(());
        }
    }

    /// Reads on until the session has its user message `nth`, counted
    /// from the one with `marker` in it.
    async fn user(&mut self, marker: &str, nth: usize) -> Result<(), String> {
        while self.users(marker)? <= nth {
            self.one().await?;
        }
        Ok(())
    }

    /// Reads on until no turn of the session is under way.
    async fn rested(&mut self) -> Result<(), String> {
        while (self.seen.iter().rev()).find_map(turn::rests) == Some(false) {
            self.on().await?;
        }
        Ok(())
    }

    /// Reads on until the turn the user message `nth` is in has ended,
    /// counted from the one with `marker` in it.
    async fn turn(&mut self, marker: &str, nth: usize) -> Result<turn::Ended, String> {
        loop {
            if let Some(turn) = turn::nth(&self.seen, marker, nth) {
                return Ok(turn);
            }
            self.on().await?;
        }
    }

    /// How many user messages the session has had from the one with
    /// `marker` in it on.
    fn users(&self, marker: &str) -> Result<usize, String> {
        turn::users_since(&self.seen, marker).ok_or_else(|| {
            format!(
                "the session `{}` has nothing of what the flow asked it",
                self.name
            )
        })
    }
}

/// Has the flow's session `name` take `prompt`, the one of `step`,
/// unless it has (`marker` is in it), once no turn of it is under way, and
/// gives the turn after once it has ended.
async fn ask(
    running: &Running,
    step: &str,
    name: &str,
    marker: &str,
    prompt: &str,
) -> Result<turn::Ended, String> {
    let session = held(running, step, name, Some(prompt)).await?;
    let mut heard = Heard::new(running, step, name, &session);
    if turn::users_since(&heard.seen, marker).is_some() {
        return heard.turn(marker, 0).await;
    }
    heard.rested().await?;
    let prompt = match turn::begun(&heard.seen) {
        true => prompt.to_string(),
        false => {
            fit(running, name, &session).await?;
            running.flow.borrow().written(name).first(prompt)
        }
    };
    // (The turn is read while the prompt is being taken: an agent may say
    // it has taken it late.)
    let mut sent = pin!(async {
        match session.prompt(prompt).await {
            Ok(()) => std::future::pending().await,
            Err(error) => format!("the session `{name}` refused what it was asked: {error}"),
        }
    });
    let mut turn = pin!(heard.turn(marker, 0));
    std::future::poll_fn(|context| {
        if let Poll::Ready(refused) = sent.as_mut().poll(context) {
            return Poll::Ready(Err(refused));
        }
        turn.as_mut().poll(context)
    })
    .await
}

/// How many user messages the flow's session `name` has had from the one
/// with `marker` in it on, as it becomes the flow's to have answered at
/// `step`.
async fn counted(running: &Running, step: &str, name: &str, marker: &str) -> Result<usize, String> {
    let session = held(running, step, name, None).await?;
    Heard::new(running, step, name, &session).users(marker)
}

/// Once the flow's session `name` has its user message `nth`, counted from
/// the one with `marker` in it: the flow stopped at `step`, and whoever
/// answers the session sends the message.
async fn heard(
    running: &Running,
    step: &str,
    name: &str,
    marker: &str,
    nth: usize,
) -> Result<(), String> {
    let session = held(running, step, name, None).await?;
    Heard::new(running, step, name, &session)
        .user(marker, nth)
        .await
}

/// What the flow's session `name` does from its user message `nth` on,
/// counted from the one with `marker` in it, once that turn has ended: the
/// flow stopped at `step`, and whoever answers the session sends the
/// message.
async fn answered(
    running: &Running,
    step: &str,
    name: &str,
    marker: &str,
    nth: usize,
) -> Result<turn::Ended, String> {
    let session = held(running, step, name, None).await?;
    let mut heard = Heard::new(running, step, name, &session);
    heard.users(marker)?;
    heard.turn(marker, nth).await
}

/// Answers the session of `step`, where the flow `id` has stopped, with
/// `text`: the flow goes on by how the turn after ends, as it does
/// whoever answers the session.
pub async fn answer(id: &str, step: &str, text: &str) -> Result<(), String> {
    let running = crate::running::running(id).ok_or("that flow is not being carried out")?;
    let name = {
        let flow = running.flow.borrow();
        let place = (flow.places().iter())
            .find(|place| place.step() == step)
            .ok_or_else(|| format!("the flow is not at the step `{step}`"))?;
        match place.stopped() {
            None if place.answered() => {
                return Err(format!(
                    "the session of the step `{step}` has been answered, and its turn is under way"
                ));
            }
            None => return Err(format!("the flow has not stopped at the step `{step}`")),
            Some(Why::Failed { error }) => {
                return Err(format!(
                    "the step `{step}` failed, and no answer carries the flow on: {error}"
                ));
            }
            Some(_) => flow.definition().steps[step].session.clone(),
        }
    };
    let session = held(&running, step, &name, None).await?;
    (session.prompt(text.to_string()).await)
        .map_err(|error| format!("the session `{name}` refused the answer: {error}"))
}

/// Shows the session of `step`, which the flow `id` is at, in a pane of
/// its own, where it is read, answered and approved as any agent session
/// is: its name in the definition, or why there is none to show. With no
/// step named, the first the flow waits on its person at, else the first
/// it is at.
pub fn open(id: &str, step: Option<&str>) -> Result<String, String> {
    let running = crate::running::running(id).ok_or("that flow is not being carried out")?;
    let flow = running.flow.borrow();
    let step = match step {
        Some(step) => (flow.places().iter())
            .find(|place| place.step() == step)
            .ok_or_else(|| format!("the flow is not at the step `{step}`"))?,
        None => (flow.places().iter())
            .find(|place| crate::shown::waits(&running, place))
            .or(flow.places().first())
            .ok_or("the flow has finished")?,
    }
    .step();
    let name = &flow.definition().steps[step].session;
    let session =
        (flow.session(name)).ok_or_else(|| format!("the session `{name}` has not been started"))?;
    session_control::open("agent", session, id);
    Ok(name.clone())
}

/// Whether `message` says its session has ended.
pub fn ended(message: &Value) -> bool {
    message["method"] == "horizon/ended"
}

/// Asks the decision model `question`: the outcome it names, how sure it
/// is of it, and how sure the settings ask it to be.
async fn decide(question: &Question) -> Result<(String, f64, f64), String> {
    const ASKED: &str = "outcome";
    let Decision {
        host,
        model,
        confidence,
    } = decision()?;
    let body = json!({
        "model": model,
        "state": question.state,
        "questions": { ASKED: {
            "type": "choice",
            "instructions": question.instructions,
            "criteria": question.criteria,
        } },
    });
    let request = http::Request {
        method: "POST".to_string(),
        url: format!("{}/v1/systemone", host.trim_end_matches('/')),
        headers: vec![("content-type".to_string(), "application/json".to_string())],
        body: body.to_string(),
    };
    let answer = (http::send(request).await)
        .map_err(|error| format!("the decision model was not asked: {error}"))?;
    if !(200..300).contains(&answer.status) {
        return Err(format!(
            "the decision model answered {}: {}",
            answer.status,
            answer.body.trim()
        ));
    }
    let answered: Value = serde_json::from_str(&answer.body)
        .map_err(|error| format!("the decision model's answer: {error}"))?;
    let outcome = &answered["answers"][ASKED];
    match (outcome["choice"].as_str(), outcome["confidence"].as_f64()) {
        (Some(choice), Some(sure)) => Ok((choice.to_string(), sure, confidence)),
        _ => Err(format!(
            "the decision model's answer names no choice: {}",
            answer.body.trim()
        )),
    }
}

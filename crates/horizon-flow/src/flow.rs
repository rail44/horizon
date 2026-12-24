//! A flow being carried out: what happened to it, a record each, and what
//! is to be done next.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::definition::{Declared, Definition, Session};

/// How the turn of a step with no `on` ends when nothing keeps the flow
/// from going on.
pub const DONE: &str = "done";
/// How any step's turn can end: the session stopped to ask.
pub const ASKS: &str = "asks";
/// How any step's turn can end: something the step did not foresee.
pub const UNEXPECTED: &str = "unexpected";

/// Something that happened to a flow. A flow is what its records fold
/// into ([`Flow::read`]): kept in order, they are all there is to keep of
/// it. A record of a step is of the place the flow is at that step: of
/// the steps under way side by side, no two are the same.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "record", rename_all = "snake_case")]
pub enum Record {
    /// It was started: the first record, and the only one of its kind.
    Started {
        definition: Definition,
        /// What was asked of the flow as a whole.
        request: String,
        /// The directory its sessions work in.
        directory: String,
        /// The sessions kept across flows its steps ask, as they were
        /// declared when it started.
        #[serde(default, skip_serializing_if = "Declared::is_empty")]
        kept: Declared,
        /// The agent's session that started it, where one did: it is told
        /// where the flow stops, and that it has finished ([`Notice`]).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        upstream: Option<String>,
    },
    /// The session the definition names `name` was started, as `id`, by
    /// `route` where whoever carries the flow out has routes.
    Session {
        name: String,
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        route: Option<Routed>,
    },
    /// The step is run once more: its prompt is the session's to have.
    /// (Written before the prompt is sent, which is sent again if it is
    /// not in the session.)
    Prompted { step: String },
    /// The session of `step`, which the flow is at, waits for a person to
    /// approve what it asks to do. The session that started the flow is
    /// told it once ([`Notice`]).
    Waiting { step: String },
    /// The turn of `step` ended, the session's last message being `said`;
    /// or, where the flow had stopped there, the turn its session was
    /// answered in did, which is told again as the step's, and `answer` is
    /// what the session was answered with. `users` is how many user
    /// messages the session has had by that end, from the flow's last
    /// prompt on. Where the turn ended in an error, `error` is what the
    /// agent told of it (empty where it told nothing).
    Ended {
        step: String,
        said: String,
        users: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answer: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// The turn of `step` ended as `outcome`, and the flow went on from
    /// it to `to`: one step, or several side by side, or none, which ends
    /// the flow.
    Moved {
        step: String,
        outcome: String,
        confidence: f64,
        to: Vec<String>,
    },
    /// The flow stopped at `step`. What else is under way side by side
    /// goes on.
    Stopped { step: String, why: Why },
    /// The session of `step`, where the flow stopped with nothing asked
    /// of it, waits to be answered from here: it has had `users` user
    /// messages from the flow's last prompt on ([`Do::Count`]).
    Counted { step: String, users: usize },
    /// The session of `step`, where the flow stopped, has been answered,
    /// by whoever answered it ([`Do::Hear`]): the turn the answer is in is
    /// under way, and is told as the step's once it has ended.
    Answered { step: String },
    /// The flow's own session `name` has ended.
    Closed { name: String },
    /// The session that started the flow was told the notice `notice`
    /// ([`Notice::nth`]).
    Told { notice: usize },
    /// The session that started the flow has ended: nothing is told it
    /// any more.
    UpstreamEnded,
}

/// What the session that started a flow is to be told of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    /// Which of the flow's notices it is, from 1 on.
    pub nth: usize,
    /// The step the flow stopped at, and why. None: it has finished, or
    /// waits for an approval.
    pub stopped: Option<(String, Why)>,
    /// The step whose session waits for a person's approval. None where it
    /// is not waiting for one.
    pub waiting: Option<String>,
    /// What was said last before it.
    pub said: String,
}

/// Why a flow stopped at a step. All but a failure leave the step's
/// session to be answered: what it does from the next user message it is
/// sent is told as the step's ([`Do::Hear`], [`Do::Await`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum Why {
    /// The session stopped to ask.
    Asks,
    /// Something the step did not foresee happened.
    Unexpected,
    /// How the turn ended was not told surely enough.
    Unsure { outcome: String, confidence: f64 },
    /// The step had been run as many times as it may be.
    Max,
    /// The step's turn ended in an error, which the agent told as `error`
    /// (empty where it told nothing of it). The session is there to be
    /// answered, as the turn's end is not told.
    Erred { error: String },
    /// The session, or telling how its turn ended, failed; or the flow's
    /// session was ended, or the flow was not carried out.
    Failed { error: String },
}

/// What a flow is doing at a step it is at.
#[derive(Clone, Debug, PartialEq)]
enum State {
    /// Come to the step, not yet run this time.
    Entering,
    /// The step's turn is under way, or about to be.
    Working,
    /// The step's turn has ended, and how is to be told.
    Deciding,
    Stopped(Why),
    /// The session of the step it stopped at has been answered, and the
    /// turn the answer is in is under way.
    Answered,
    /// Come to the step, a `join`, which waits for the steps under way
    /// side by side to come to it too.
    Joining,
}

/// A step a flow is at. A flow is at one, or, where a step started
/// several side by side, at one for each of those until they have all
/// come to their `join` step.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    step: String,
    state: State,
    /// What the turns of the steps it was come to from ended with, by
    /// the steps' names: one, or, for a `join` step, one of each of the
    /// steps that came to it.
    before: Vec<(String, String)>,
    /// What the step's turn that ended last ended with.
    said: Option<String>,
    /// The error that turn ended in, where it did.
    erred: Option<String>,
}

impl Place {
    fn entered(step: &str, state: State, before: Vec<(String, String)>) -> Self {
        Self {
            step: step.to_string(),
            state,
            before,
            said: None,
            erred: None,
        }
    }

    pub fn step(&self) -> &str {
        &self.step
    }

    /// What was said last here: what the step's turn that ended last ended
    /// with, else what the steps before did.
    pub fn said(&self) -> &str {
        (self.said.as_deref())
            .or_else(|| self.before.last().map(|(_, said)| said.as_str()))
            .unwrap_or_default()
    }

    /// Why the flow stopped here, where it has.
    pub fn stopped(&self) -> Option<&Why> {
        match &self.state {
            State::Stopped(why) => Some(why),
            _ => None,
        }
    }

    /// Whether the step waits here for the others under way to come to
    /// it.
    pub fn joining(&self) -> bool {
        self.state == State::Joining
    }

    /// Whether the flow stopped here, and the turn its session was
    /// answered in is under way.
    pub fn answered(&self) -> bool {
        self.state == State::Answered
    }
}

/// What the session of a step the flow had stopped at was answered with.
#[derive(Clone, Debug, PartialEq)]
struct Answer {
    step: String,
    /// What the session had said last. None: the step had not been run
    /// this time.
    said: Option<String>,
    answer: String,
}

/// What is to be done next at a step a flow is at.
#[derive(Clone, Debug, PartialEq)]
pub enum Do {
    /// Nothing outside the flow: the record is to be kept and taken in.
    Note(Record),
    /// The session `session` is to have had `prompt`, and its turn after
    /// it is to be awaited: what it says last is the turn's
    /// [`Record::Ended`]. The prompt is in the session already where
    /// `marker`, its last line, is.
    Ask {
        /// The session's name in the definition. Not started yet where
        /// [`Flow::session`] has none for it.
        session: String,
        marker: String,
        prompt: String,
    },
    /// How the turn ended is to be told: [`Flow::decided`] makes the
    /// record of the answer.
    Decide(Question),
    /// The flow stopped at a step it had not asked its session anything
    /// at, and others may have asked the session since the flow last did:
    /// the user messages `session` has had from the one with `marker` in
    /// it on are to be counted ([`Record::Counted`]).
    Count { session: String, marker: String },
    /// The flow stopped at a step whose session can be answered: the next
    /// user message of `session` is to be awaited, which is the record
    /// [`Record::Answered`]. It is the message `nth`, counted from the one
    /// with `marker` in it, the last prompt the flow sent, which is 0.
    Hear {
        session: String,
        marker: String,
        nth: usize,
    },
    /// The session of a step the flow stopped at has been answered, with
    /// its user message `nth` (as [`Do::Hear`] counts it): the end of the
    /// turn it is in is to be awaited. What it says and what the session
    /// says last are that turn's [`Record::Ended`].
    Await {
        session: String,
        marker: String,
        nth: usize,
    },
}

/// The route a session was started by.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Routed {
    /// The route's name.
    pub name: String,
    pub by: By,
    /// Why none was picked, of [`By::First`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

/// How a session came by its route.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum By {
    /// The definition names it.
    Definition,
    /// It was picked for what the session is asked first.
    Picked,
    /// It is the only one there is.
    Only,
    /// None could be picked, and it is the first.
    First,
}

/// What is asked to tell how a step's turn ended: one of `criteria`'s
/// names, each with what tells it.
#[derive(Clone, Debug, PartialEq)]
pub struct Question {
    pub instructions: String,
    /// What the answer is told from.
    pub state: Value,
    pub criteria: BTreeMap<String, String>,
}

/// A flow being carried out.
#[derive(Clone, Debug)]
pub struct Flow {
    id: String,
    definition: Definition,
    request: String,
    directory: String,
    kept: Declared,
    /// The sessions started, by their names in the definition.
    sessions: BTreeMap<String, String>,
    /// The routes they were started by.
    routes: BTreeMap<String, Routed>,
    /// How many times each step has been run.
    runs: BTreeMap<String, u32>,
    /// The steps whose session waiting for an approval has been noted, by
    /// the run of the step it was noted in.
    waiting: BTreeMap<String, u32>,
    /// The sessions that have ended, of the flow's own.
    closed: BTreeSet<String>,
    /// The last prompt sent to each session, by the session's name: its
    /// marker, and how many user messages of the session's from that
    /// prompt on the flow knows of. None where others are to be counted.
    asked: BTreeMap<String, (String, Option<usize>)>,
    /// The answers its sessions have had where it stopped, in order.
    answers: Vec<Answer>,
    /// The steps it is at, in the order they were started in. None: it
    /// has finished.
    places: Vec<Place>,
    /// The session that started it, where one did and has not ended.
    upstream: Option<String>,
    /// How many notices there have been for that session, and those it
    /// has not been told.
    notices: usize,
    owed: Vec<Notice>,
}

impl Flow {
    /// The flow `id` that `records` tell of, in order; or why they tell of
    /// none.
    pub fn read(id: &str, records: impl IntoIterator<Item = Record>) -> Result<Self, String> {
        let mut records = records.into_iter();
        let Some(Record::Started {
            definition,
            request,
            directory,
            kept,
            upstream,
        }) = records.next()
        else {
            return Err(format!("the flow {id} has no record of its start"));
        };
        definition.check(&kept)?;
        let mut flow = Self {
            id: id.to_string(),
            places: vec![Place::entered(
                &definition.start,
                State::Entering,
                Vec::new(),
            )],
            definition,
            request,
            directory,
            kept,
            sessions: BTreeMap::new(),
            routes: BTreeMap::new(),
            runs: BTreeMap::new(),
            waiting: BTreeMap::new(),
            closed: BTreeSet::new(),
            asked: BTreeMap::new(),
            answers: Vec::new(),
            upstream,
            notices: 0,
            owed: Vec::new(),
        };
        for record in records {
            flow.take_in(&record);
        }
        Ok(flow)
    }

    /// Which of its places is at `step` doing what `doing` holds of.
    fn place(&self, step: &str, doing: impl Fn(&State) -> bool) -> Option<usize> {
        (self.places.iter()).position(|place| place.step == step && doing(&place.state))
    }

    /// Takes in what happened. A record that does not follow from where
    /// the flow is leaves it there.
    pub fn take_in(&mut self, record: &Record) {
        match record {
            Record::Started { .. } => {}
            Record::Session { name, id, route } => {
                self.sessions.insert(name.clone(), id.clone());
                self.closed.remove(name);
                if let Some(route) = route {
                    self.routes.insert(name.clone(), route.clone());
                }
            }
            Record::Prompted { step } => {
                let Some(at) = self.place(step, |state| *state == State::Entering) else {
                    return;
                };
                *self.runs.entry(step.clone()).or_default() += 1;
                let session = self.definition.steps[step].session.clone();
                self.asked.insert(session, (self.marker(step), Some(0)));
                self.places[at].state = State::Working;
            }
            Record::Waiting { step } => {
                let under_way = |state: &State| matches!(state, State::Working | State::Answered);
                let Some(at) = self.place(step, under_way) else {
                    return;
                };
                let run = self.runs(step);
                if self.waiting.get(step) == Some(&run) {
                    return;
                }
                self.waiting.insert(step.clone(), run);
                let said = self.places[at].said().to_string();
                self.owe(None, Some(step.clone()), said);
            }
            Record::Ended {
                step,
                said,
                users,
                answer,
                error,
            } => {
                // The turn under way; or, where the flow stopped, the
                // turn its session was answered in.
                let awaited = |state: &State| matches!(state, State::Working | State::Answered);
                let Some(at) = self.place(step, awaited) else {
                    return;
                };
                let session = &self.definition.steps[step].session;
                if let Some((_, known)) = self.asked.get_mut(session) {
                    *known = Some(*users);
                }
                let before = self.places[at].said.replace(said.clone());
                self.places[at].erred = error.clone();
                self.places[at].state = State::Deciding;
                if let Some(answer) = answer {
                    self.answers.push(Answer {
                        step: step.clone(),
                        said: before,
                        answer: answer.clone(),
                    });
                }
            }
            Record::Moved { step, to, .. } => {
                let Some(at) = self.place(step, |state| *state == State::Deciding) else {
                    return;
                };
                let from = self.places.remove(at);
                // (An approval it waited for was given, and it went on.)
                (self.owed).retain(|notice| notice.waiting.as_deref() != Some(step.as_str()));
                let said = from.said.unwrap_or_default();
                let before = vec![(from.step, said.clone())];
                for (nth, next) in to.iter().enumerate() {
                    let state = match self.definition.steps.get(next) {
                        Some(step) if step.join => State::Joining,
                        _ => State::Entering,
                    };
                    (self.places).insert(at + nth, Place::entered(next, state, before.clone()));
                }
                self.join();
                if self.finished() {
                    self.owe(None, None, said);
                }
            }
            Record::Stopped { step, why } => {
                let Some(at) = self.place(step, |state| *state != State::Joining) else {
                    return;
                };
                self.places[at].state = State::Stopped(why.clone());
                if *why == Why::Max {
                    let session = &self.definition.steps[step].session;
                    if let Some((_, known)) = self.asked.get_mut(session) {
                        *known = None;
                    }
                }
                let said = self.places[at].said().to_string();
                // (A stop is told instead of an approval it waited for.)
                (self.owed).retain(|notice| notice.waiting.as_deref() != Some(step.as_str()));
                self.owe(Some((step.clone(), why.clone())), None, said);
            }
            Record::Counted { step, users } => {
                let stopped = |state: &State| matches!(state, State::Stopped(_));
                if self.place(step, stopped).is_none() {
                    return;
                }
                let session = &self.definition.steps[step].session;
                if let Some((_, known)) = self.asked.get_mut(session) {
                    *known = Some(*users);
                }
            }
            Record::Answered { step } => {
                let answerable = |state: &State| matches!(state, State::Stopped(why) if !matches!(why, Why::Failed { .. }));
                let Some(at) = self.place(step, answerable) else {
                    return;
                };
                self.places[at].state = State::Answered;
                // (A stop that has been answered is no news any more.)
                (self.owed).retain(|notice| {
                    (notice.stopped.as_ref()).is_none_or(|(stopped, _)| stopped != step)
                        && notice.waiting.as_deref() != Some(step.as_str())
                });
            }
            Record::Closed { name } => _ = self.closed.insert(name.clone()),
            Record::Told { notice } => self.owed.retain(|owed| owed.nth != *notice),
            Record::UpstreamEnded => {
                self.upstream = None;
                self.owed.clear();
            }
        }
    }

    /// Has the session that started the flow, where one did, to be told
    /// that it stopped, that it waits for an approval, or that it finished.
    fn owe(&mut self, stopped: Option<(String, Why)>, waiting: Option<String>, said: String) {
        if self.upstream.is_none() {
            return;
        }
        self.notices += 1;
        self.owed.push(Notice {
            nth: self.notices,
            stopped,
            waiting,
            said,
        });
    }

    /// Where every step under way has come to the `join` step, the flow
    /// is at that step alone, which has what each of them ended with.
    fn join(&mut self) {
        let Some(first) = self.places.first() else {
            return;
        };
        if !self.places.iter().all(Place::joining) {
            return;
        }
        let step = first.step.clone();
        let before = (self.places.drain(..))
            .flat_map(|place| place.before)
            .collect();
        self.places = vec![Place::entered(&step, State::Entering, before)];
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn definition(&self) -> &Definition {
        &self.definition
    }

    /// What was asked of the flow as a whole.
    pub fn request(&self) -> &str {
        &self.request
    }

    /// The directory its sessions work in.
    pub fn directory(&self) -> &str {
        &self.directory
    }

    /// The agent's session that started it, where one did and has not
    /// ended.
    pub fn upstream(&self) -> Option<&str> {
        self.upstream.as_deref()
    }

    /// What the session that started it is to be told next, if anything.
    pub fn owed(&self) -> Option<&Notice> {
        self.owed.first()
    }

    /// The line that ends the message `notice` is told in: what tells it
    /// apart in the session.
    pub fn notice_marker(&self, notice: &Notice) -> String {
        format!("(flow {} notice #{})", self.id, notice.nth)
    }

    /// The session `name` its steps ask, as it is written: the flow's
    /// own, else the one kept across flows.
    pub fn written(&self, name: &str) -> &Session {
        (self.definition.sessions.get(name))
            .or_else(|| self.kept.get(name))
            .expect("a flow read is checked: its steps' sessions are written")
    }

    /// Whether the session `name` is one kept across flows: none of the
    /// flow's own, which end with it.
    pub fn keeps(&self, name: &str) -> bool {
        !self.definition.sessions.contains_key(name) && self.kept.contains_key(name)
    }

    /// The session started for the definition's `name`, if one was.
    pub fn session(&self, name: &str) -> Option<&str> {
        self.sessions.get(name).map(String::as_str)
    }

    /// The flow's own sessions that have been started and have not ended,
    /// by their names in the definition, each with its id.
    pub fn open(&self) -> Vec<(String, String)> {
        (self.sessions.iter())
            .filter(|(name, _)| self.definition.sessions.contains_key(*name))
            .filter(|(name, _)| !self.closed.contains(*name))
            .map(|(name, id)| (name.clone(), id.clone()))
            .collect()
    }

    /// The route the session of the definition's `name` was started by,
    /// if by one.
    pub fn route(&self, name: &str) -> Option<&Routed> {
        self.routes.get(name)
    }

    /// The steps it is at, in the order they were started in: one, or
    /// those under way side by side; none once it has finished.
    pub fn places(&self) -> &[Place] {
        &self.places
    }

    pub fn finished(&self) -> bool {
        self.places.is_empty()
    }

    /// How many times `step` has been run.
    pub fn runs(&self, step: &str) -> u32 {
        self.runs.get(step).copied().unwrap_or_default()
    }

    /// Whether the session of `step` waiting for an approval has been noted
    /// in this run of it ([`Record::Waiting`]).
    pub fn waiting_noted(&self, step: &str) -> bool {
        self.waiting.get(step) == Some(&self.runs(step))
    }

    /// What is to be done next, at each step it is at where anything is,
    /// by the step's name. Nothing is where the flow failed, where a
    /// `join` step waits for the others, and once the flow has finished.
    pub fn next(&self) -> Vec<(String, Do)> {
        (self.places.iter())
            .filter_map(|place| Some((place.step.clone(), self.next_at(place)?)))
            .collect()
    }

    fn next_at(&self, place: &Place) -> Option<Do> {
        let step = &place.step;
        let session = || self.definition.steps[step].session.clone();
        Some(match &place.state {
            State::Entering => {
                let used_up =
                    (self.definition.steps[step].max).is_some_and(|max| self.runs(step) >= max);
                Do::Note(match used_up {
                    true => Record::Stopped {
                        step: step.clone(),
                        why: Why::Max,
                    },
                    false => Record::Prompted { step: step.clone() },
                })
            }
            State::Working => {
                let marker = self.marker(step);
                Do::Ask {
                    session: session(),
                    prompt: self.prompt(place, &marker),
                    marker,
                }
            }
            // (A turn that ended in an error has no end to tell.)
            State::Deciding if let Some(error) = &place.erred => Do::Note(Record::Stopped {
                step: step.clone(),
                why: Why::Erred {
                    error: error.clone(),
                },
            }),
            State::Deciding => Do::Decide(self.question(place)),
            State::Stopped(Why::Failed { .. }) | State::Joining => return None,
            State::Stopped(_) => {
                // (A session never asked has no turn to await.)
                match self.asked.get(&session()).cloned()? {
                    (marker, None) => Do::Count {
                        session: session(),
                        marker,
                    },
                    (marker, Some(nth)) => Do::Hear {
                        session: session(),
                        marker,
                        nth,
                    },
                }
            }
            State::Answered => {
                let (marker, nth) = self.asked.get(&session()).cloned()?;
                Do::Await {
                    session: session(),
                    marker,
                    nth: nth?,
                }
            }
        })
    }

    /// The line that ends the prompt of `step` as it is run this time:
    /// what tells the prompt apart in the session.
    fn marker(&self, step: &str) -> String {
        format!("(flow {} {step} #{})", self.id, self.runs(step))
    }

    /// What the session of the step at `place` is asked: what was asked
    /// of the flow, what other sessions were answered where it stopped,
    /// the step's own prompt, and what the turns before ended with.
    fn prompt(&self, place: &Place, marker: &str) -> String {
        let mut parts = Vec::new();
        if !self.request.trim().is_empty() {
            parts.push(format!(
                "What the flow was asked:\n\n{}",
                self.request.trim()
            ));
        }
        // (Its own answers the session has had.)
        let session = |step: &str| &self.definition.steps[step].session;
        let answers =
            (self.answers.iter()).filter(|answer| session(&answer.step) != session(&place.step));
        for Answer { step, said, answer } in answers {
            parts.push(format!(
                "The flow stopped at the step `{step}`, and went on once its session was \
                 answered."
            ));
            if let Some(said) = said.as_deref().filter(|said| !said.trim().is_empty()) {
                parts.push(format!("What the session had said:\n\n{}", said.trim()));
            }
            parts.push(format!("What it was answered:\n\n{}", answer.trim()));
        }
        parts.push(format!(
            "This step:\n\n{}",
            self.definition.steps[&place.step].prompt.trim()
        ));
        let before: Vec<&(String, String)> = (place.before.iter())
            .filter(|(_, said)| !said.trim().is_empty())
            .collect();
        match before.as_slice() {
            [] => {}
            // (One step before, unless this one waited for several: then
            // each is said by its name, even where only one said
            // anything.)
            [(_, said)] if place.before.len() == 1 => parts.push(format!(
                "What the step before ended with:\n\n{}",
                said.trim()
            )),
            several => {
                parts.push("What the steps before ended with:".to_string());
                for (step, said) in several {
                    parts.push(format!("`{step}`:\n\n{}", said.trim()));
                }
            }
        }
        parts.push(marker.to_string());
        parts.join("\n\n")
    }

    /// The ways the turn of the step at `place` can end, each with what
    /// tells it: the step's own, and the two every step has.
    fn question(&self, place: &Place) -> Question {
        let step = &self.definition.steps[&place.step];
        let mut criteria: BTreeMap<String, String> = (step.on.iter())
            .map(|(name, outcome)| (name.clone(), outcome.when.clone()))
            .collect();
        if criteria.is_empty() {
            criteria.insert(
                DONE.to_string(),
                "The session did everything the step asked of it.".to_string(),
            );
        }
        criteria.insert(
            ASKS.to_string(),
            "The session stopped to ask for a decision, or for something it needs before it \
             can go on."
                .to_string(),
        );
        criteria.insert(
            UNEXPECTED.to_string(),
            "Something the step did not foresee happened, or the session stopped without \
             doing everything it was asked."
                .to_string(),
        );
        Question {
            instructions: "A session was asked to do one step of a flow, and its turn has \
                           ended. Tell how the turn ended from what the session said last. A \
                           turn that ended having done only part of what the step asked of it \
                           did not end as `done`."
                .to_string(),
            state: json!({
                "request": self.request,
                "step": step.prompt,
                "said": place.said.as_deref().unwrap_or_default(),
            }),
            criteria,
        }
    }

    /// The record of the turn of `step` having been told to end as
    /// `outcome`, that sure (`confidence`, of 1): the flow goes on from
    /// the step where that is one of the step's own and at least as sure
    /// as `threshold`, and stops there otherwise.
    pub fn decided(&self, step: &str, outcome: &str, confidence: f64, threshold: f64) -> Record {
        let stopped = |why| Record::Stopped {
            step: step.to_string(),
            why,
        };
        if self
            .place(step, |state| *state == State::Deciding)
            .is_none()
        {
            return stopped(Why::Failed {
                error: format!("no turn's end was to be told at `{step}`"),
            });
        }
        let written = &self.definition.steps[step];
        let to = match written.on.get(outcome) {
            Some(own) => Some(own.next.clone()),
            None if written.on.is_empty() && outcome == DONE => Some(written.next.clone()),
            None => None,
        };
        stopped(match (outcome, to) {
            (ASKS, _) => Why::Asks,
            (UNEXPECTED, _) => Why::Unexpected,
            (_, None) => Why::Failed {
                error: format!("the turn was told to end as `{outcome}`, which the step has not"),
            },
            (_, Some(_)) if confidence < threshold => Why::Unsure {
                outcome: outcome.to_string(),
                confidence,
            },
            (_, Some(to)) => {
                return Record::Moved {
                    step: step.to_string(),
                    outcome: outcome.to_string(),
                    confidence,
                    to,
                };
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::definition::tests::{REVIEWED, SIDE_BY_SIDE};

    fn started_as(definition: &str, request: &str) -> Flow {
        let definition = Definition::from_toml(definition, &Declared::new()).expect("the flow");
        Flow::read(
            "f1",
            [Record::Started {
                definition,
                request: request.to_string(),
                directory: "/work".to_string(),
                kept: Declared::new(),
                upstream: None,
            }],
        )
        .expect("a flow")
    }

    #[test]
    fn the_session_that_started_a_flow_is_told_its_stops_and_its_end() {
        let definition = Definition::from_toml(REVIEWED, &Declared::new()).expect("the flow");
        let start = definition.start.clone();
        let mut records = vec![Record::Started {
            definition,
            request: String::new(),
            directory: "/work".to_string(),
            kept: Declared::new(),
            upstream: Some("s0".to_string()),
        }];
        let ended = |said: &str| ended(&start, said);
        let answered = || answered(&start);
        let stopped = || Record::Stopped {
            step: start.clone(),
            why: Why::Asks,
        };
        records.extend([
            Record::Prompted {
                step: start.clone(),
            },
            ended("which branch?"),
            stopped(),
        ]);
        // (As a log has them, which is all a flow resumed has.)
        let read = |records: &[Record]| {
            let lines = (records.iter()).map(|record| serde_json::to_string(record).unwrap());
            let read = lines.map(|line| serde_json::from_str(&line).unwrap());
            Flow::read("f1", read).expect("a flow")
        };
        let owed = read(&records).owed().cloned().expect("a notice");
        let expected = Notice {
            nth: 1,
            stopped: Some((start.clone(), Why::Asks)),
            waiting: None,
            said: "which branch?".to_string(),
        };
        assert_eq!(owed, expected);
        assert_eq!(read(&records).notice_marker(&owed), "(flow f1 notice #1)");

        // Told, it is owed no more; nor is one answered before it was.
        let mut told = records.clone();
        told.push(Record::Told { notice: 1 });
        assert_eq!(read(&told).owed(), None);
        records.push(answered());
        assert_eq!(read(&records).owed(), None);
        records.push(ended("and now?"));
        records.push(stopped());
        assert_eq!(read(&records).owed().map(|notice| notice.nth), Some(2));

        // The end is told with what was said last.
        told.extend([
            answered(),
            ended("done on main"),
            Record::Moved {
                step: start.clone(),
                outcome: DONE.to_string(),
                confidence: 1.0,
                to: Vec::new(),
            },
        ]);
        let flow = read(&told);
        let owed = flow.owed().expect("a notice");
        assert!(flow.finished());
        assert_eq!(
            (owed.nth, &owed.stopped, owed.said.as_str()),
            (2, &None, "done on main")
        );
        // Nothing is owed a session that has ended.
        told.push(Record::UpstreamEnded);
        assert_eq!(read(&told).owed(), None);
        assert_eq!(read(&told).upstream(), None);
    }

    #[test]
    fn the_session_that_started_a_flow_is_told_when_a_step_waits_for_an_approval() {
        let definition = Definition::from_toml(REVIEWED, &Declared::new()).expect("the flow");
        let start = definition.start.clone();
        let started = Record::Started {
            definition,
            request: String::new(),
            directory: "/work".to_string(),
            kept: Declared::new(),
            upstream: Some("s0".to_string()),
        };
        // (As a log has them, which is all a flow resumed has.)
        let read = |records: &[Record]| {
            let lines = (records.iter()).map(|record| serde_json::to_string(record).unwrap());
            let read = lines.map(|line| serde_json::from_str(&line).unwrap());
            Flow::read("f1", read).expect("a flow")
        };
        let waiting = Record::Waiting {
            step: start.clone(),
        };
        let records = [
            started,
            Record::Prompted {
                step: start.clone(),
            },
            waiting.clone(),
        ];
        let flow = read(&records);
        let owed = flow.owed().cloned().expect("a notice");
        assert_eq!(
            owed,
            Notice {
                nth: 1,
                stopped: None,
                waiting: Some(start.clone()),
                said: String::new(),
            }
        );
        assert!(flow.waiting_noted(&start));
        // (A waiting noted in a run of the step is told once.)
        let mut again = records.to_vec();
        again.push(waiting);
        assert_eq!(read(&again).owed().map(|notice| notice.nth), Some(1));
        // Told, it is owed no more.
        let mut told = records.to_vec();
        told.push(Record::Told { notice: 1 });
        assert_eq!(read(&told).owed(), None);
        // A stop at the step is told instead of the approval it waited for.
        let mut stopped = records.to_vec();
        stopped.push(Record::Stopped {
            step: start.clone(),
            why: Why::Asks,
        });
        let flow = read(&stopped);
        let owed = flow.owed().expect("a notice");
        assert_eq!(
            (owed.nth, owed.stopped.is_some(), owed.waiting.as_deref()),
            (2, true, None)
        );
        // Going on from the step leaves an untold waiting behind.
        let mut moved = records.to_vec();
        moved.push(ended(&start, "ok"));
        moved.push(Record::Moved {
            step: start,
            outcome: DONE.to_string(),
            confidence: 1.0,
            to: vec!["review".to_string()],
        });
        assert_eq!(read(&moved).owed(), None);
    }

    #[test]
    fn a_session_kept_across_flows_is_asked_as_it_was_declared() {
        let owner = Session {
            role: "Owns the domain.".to_string(),
            route: Some("hard".to_string()),
        };
        let kept = Declared::from([("owner".to_string(), owner.clone())]);
        let text = REVIEWED.replacen("session = \"reviewer\"", "session = \"owner\"", 1);
        let definition = Definition::from_toml(&text, &kept).expect("the flow");
        let started = Record::Started {
            definition,
            request: String::new(),
            directory: "/work".to_string(),
            kept,
            upstream: None,
        };
        // (As a line of a log, which is all a flow resumed has of it.)
        let line = serde_json::to_string(&started).expect("as JSON");
        let flow =
            Flow::read("f1", [serde_json::from_str(&line).expect("a record")]).expect("a flow");
        assert!(flow.keeps("owner") && !flow.keeps("implementer"));
        assert_eq!(flow.written("owner"), &owner);
        assert_eq!(flow.written("implementer").route, None);
    }

    fn started(request: &str) -> Flow {
        started_as(REVIEWED, request)
    }

    /// The steps the flow is at.
    fn at(flow: &Flow) -> Vec<&str> {
        flow.places().iter().map(Place::step).collect()
    }

    /// What is to be done next at `step`.
    fn next_at(flow: &Flow, step: &str) -> Option<Do> {
        (flow.next().into_iter()).find_map(|(at, next)| (at == step).then_some(next))
    }

    /// What is to be done next at the one step the flow is at.
    fn next(flow: &Flow) -> Option<Do> {
        let mut next = flow.next();
        assert!(next.len() <= 1, "more than one step is under way: {next:?}");
        next.pop().map(|(_, next)| next)
    }

    fn ended(step: &str, said: &str) -> Record {
        ended_by(step, said, 1)
    }

    /// The turn of `step` ended, its session having had `users` user
    /// messages from the flow's last prompt on.
    fn ended_by(step: &str, said: &str, users: usize) -> Record {
        Record::Ended {
            step: step.to_string(),
            said: said.to_string(),
            users,
            answer: None,
            error: None,
        }
    }

    /// The session of `step`, where the flow stopped, was answered.
    fn answered(step: &str) -> Record {
        Record::Answered {
            step: step.to_string(),
        }
    }

    fn stopped(step: &str, why: Why) -> Record {
        Record::Stopped {
            step: step.to_string(),
            why,
        }
    }

    /// Enters `step`: the record made, taken in.
    fn enter(flow: &mut Flow, step: &str) -> Record {
        let Some(Do::Note(entered)) = next_at(flow, step) else {
            panic!("the flow is not at `{step}` to enter: {:?}", flow.next());
        };
        flow.take_in(&entered);
        entered
    }

    /// Runs `step`, which the flow is at: its turn ends with `said` and
    /// is told to end as `outcome`, surely. The records made, in order.
    fn run_at(flow: &mut Flow, step: &str, said: &str, outcome: &str) -> Vec<Record> {
        let entered = enter(flow, step);
        if matches!(entered, Record::Stopped { .. }) {
            return vec![entered];
        }
        std::assert_matches!(next_at(flow, step), Some(Do::Ask { .. }));
        let ended = ended(step, said);
        flow.take_in(&ended);
        std::assert_matches!(next_at(flow, step), Some(Do::Decide(_)));
        let decided = flow.decided(step, outcome, 0.95, 0.8);
        flow.take_in(&decided);
        vec![entered, ended, decided]
    }

    /// Runs the one step the flow is at ([`run_at`]).
    fn run(flow: &mut Flow, said: &str, outcome: &str) -> Vec<Record> {
        let [step] = at(flow)[..] else {
            panic!("the flow is not at one step: {:?}", at(flow));
        };
        let step = step.to_string();
        run_at(flow, &step, said, outcome)
    }

    #[test]
    fn a_flow_goes_from_step_to_step_to_its_end() {
        let mut flow = started("add a flag");
        let mut passed = Vec::new();
        for (said, outcome) in [
            ("committed", DONE),
            ("two findings", "findings"),
            ("fixed", DONE),
            ("fine now", "pass"),
            ("green", "ok"),
            ("landed", DONE),
        ] {
            passed.extend(at(&flow).iter().map(|step| step.to_string()));
            run(&mut flow, said, outcome);
        }
        assert_eq!(
            passed,
            ["implement", "review", "fix", "review", "gate", "land"]
        );
        assert!(flow.finished());
        assert_eq!(flow.next(), []);
        assert_eq!(flow.runs("review"), 2);
    }

    #[test]
    fn a_step_is_asked_with_the_request_its_prompt_and_what_came_before() {
        let mut flow = started("add a flag");
        run(&mut flow, "committed on branch x", DONE);
        enter(&mut flow, "review");
        let Some(Do::Ask {
            session,
            marker,
            prompt,
        }) = next(&flow)
        else {
            panic!("not asking");
        };
        assert_eq!(session, "reviewer");
        assert_eq!(marker, "(flow f1 review #1)");
        assert_eq!(
            prompt,
            "What the flow was asked:\n\nadd a flag\n\n\
             This step:\n\nReview the branch's diff.\n\n\
             What the step before ended with:\n\ncommitted on branch x\n\n\
             (flow f1 review #1)"
        );
    }

    #[test]
    fn a_step_is_asked_with_what_other_sessions_were_answered() {
        let mut flow = started("add a flag");
        enter(&mut flow, "implement");
        flow.take_in(&ended("implement", "which branch?"));
        flow.take_in(&stopped("implement", Why::Asks));
        flow.take_in(&answered("implement"));
        flow.take_in(&Record::Ended {
            step: "implement".to_string(),
            said: "committed on branch x".to_string(),
            users: 2,
            answer: Some("on x\n".to_string()),
            error: None,
        });
        let moved = flow.decided("implement", DONE, 0.95, 0.8);
        flow.take_in(&moved);
        enter(&mut flow, "review");
        let asked = |flow: &Flow| match next(flow) {
            Some(Do::Ask { prompt, .. }) => prompt,
            other => panic!("not asking: {other:?}"),
        };
        assert_eq!(
            asked(&flow),
            "What the flow was asked:\n\nadd a flag\n\n\
             The flow stopped at the step `implement`, and went on once its session was \
             answered.\n\n\
             What the session had said:\n\nwhich branch?\n\n\
             What it was answered:\n\non x\n\n\
             This step:\n\nReview the branch's diff.\n\n\
             What the step before ended with:\n\ncommitted on branch x\n\n\
             (flow f1 review #1)"
        );
        // The session that was answered is not told it again.
        flow.take_in(&ended("review", "a typo"));
        let moved = flow.decided("review", "findings", 0.95, 0.8);
        flow.take_in(&moved);
        enter(&mut flow, "fix");
        assert!(!asked(&flow).contains("which branch?"), "{}", asked(&flow));
    }

    #[test]
    fn a_step_run_again_is_told_apart_from_the_time_before() {
        let mut flow = started("");
        for (said, outcome) in [("", DONE), ("", "findings"), ("", DONE)] {
            run(&mut flow, said, outcome);
        }
        enter(&mut flow, "review");
        std::assert_matches!(
            next(&flow),
            Some(Do::Ask { marker, .. }) if marker == "(flow f1 review #2)"
        );
    }

    #[test]
    fn the_end_of_a_turn_is_told_among_the_steps_own_and_every_steps() {
        let mut flow = started("add a flag");
        run(&mut flow, "committed", DONE);
        enter(&mut flow, "review");
        flow.take_in(&ended("review", "looks right"));
        let Some(Do::Decide(question)) = next(&flow) else {
            panic!("not deciding");
        };
        let names: Vec<&str> = question.criteria.keys().map(String::as_str).collect();
        assert_eq!(names, ["asks", "findings", "pass", "unexpected"]);
        assert_eq!(question.criteria["pass"], "Nothing is to be fixed.");
        assert_eq!(question.state["said"], "looks right");
        assert_eq!(question.state["step"], "Review the branch's diff.");
    }

    #[test]
    fn a_step_with_no_outcomes_of_its_own_can_be_done() {
        let mut flow = started("");
        enter(&mut flow, "implement");
        flow.take_in(&ended("implement", ""));
        let Some(Do::Decide(question)) = next(&flow) else {
            panic!("not deciding");
        };
        let names: Vec<&str> = question.criteria.keys().map(String::as_str).collect();
        assert_eq!(names, ["asks", "done", "unexpected"]);
        // (A turn that did only part of what the step asked is not `done`.)
        assert!(
            question.criteria[DONE].contains("everything"),
            "{:?}",
            question.criteria
        );
        assert!(
            question.criteria[UNEXPECTED].contains("without doing everything"),
            "{:?}",
            question.criteria
        );
        assert!(
            question.instructions.contains("only part"),
            "{}",
            question.instructions
        );
    }

    #[test]
    fn a_step_run_as_often_as_it_may_be_stops_the_flow() {
        let mut flow = started("");
        run(&mut flow, "", DONE);
        for _ in 0..3 {
            run(&mut flow, "", "findings");
            run(&mut flow, "", DONE);
        }
        run(&mut flow, "", "findings");
        assert_eq!(at(&flow), ["fix"]);
        let made = run(&mut flow, "", DONE);
        assert_eq!(made, [stopped("fix", Why::Max)]);
        assert_eq!(flow.places()[0].stopped(), Some(&Why::Max));
        assert_eq!(at(&flow), ["fix"]);
        // What its session has been asked since the flow last did is no
        // answer: it is counted first.
        let (session, marker) = ("implementer".to_string(), "(flow f1 fix #3)".to_string());
        let count = Do::Count {
            session: session.clone(),
            marker: marker.clone(),
        };
        assert_eq!(next(&flow), Some(count));
        flow.take_in(&Record::Counted {
            step: "fix".to_string(),
            users: 4,
        });
        // What it does next, once it has been answered, is the step's
        // turn.
        let heard = Do::Hear {
            session: session.clone(),
            marker: marker.clone(),
            nth: 4,
        };
        assert_eq!(next(&flow), Some(heard));
        flow.take_in(&answered("fix"));
        let awaited = Do::Await {
            session,
            marker,
            nth: 4,
        };
        assert_eq!(next(&flow), Some(awaited));
        flow.take_in(&ended_by("fix", "fixed by hand", 5));
        let moved = flow.decided("fix", DONE, 0.95, 0.8);
        flow.take_in(&moved);
        assert_eq!(at(&flow), ["review"]);
        assert_eq!(flow.runs("fix"), 3);
    }

    /// The flow at the end of its first step's turn.
    fn deciding() -> Flow {
        let mut flow = started("");
        enter(&mut flow, "implement");
        flow.take_in(&ended("implement", "which branch?"));
        flow
    }

    #[test]
    fn a_turn_that_ended_in_an_error_stops_the_flow_with_it_untold() {
        let mut flow = started("");
        enter(&mut flow, "implement");
        flow.take_in(&Record::Ended {
            step: "implement".to_string(),
            said: String::new(),
            users: 1,
            answer: None,
            error: Some("usage cap reached".to_string()),
        });
        // No end of it is to be told: it stops with the error.
        let erred = stopped(
            "implement",
            Why::Erred {
                error: "usage cap reached".to_string(),
            },
        );
        assert_eq!(next(&flow), Some(Do::Note(erred.clone())));
        flow.take_in(&erred);
        // Its session is there to be answered, and the turn after is told
        // as the step's.
        std::assert_matches!(next(&flow), Some(Do::Hear { nth: 1, .. }));
        flow.take_in(&answered("implement"));
        flow.take_in(&ended_by("implement", "committed", 2));
        std::assert_matches!(next(&flow), Some(Do::Decide(_)));
    }

    #[test]
    fn a_session_that_asks_stops_the_flow() {
        let flow = deciding();
        let record = flow.decided("implement", ASKS, 0.99, 0.8);
        assert_eq!(record, stopped("implement", Why::Asks));
    }

    #[test]
    fn a_stopped_flows_session_answered_has_its_next_turn_told_as_the_steps() {
        let mut flow = deciding();
        let asked = flow.decided("implement", ASKS, 0.99, 0.8);
        flow.take_in(&asked);
        let heard = |nth| Do::Hear {
            session: "implementer".to_string(),
            marker: "(flow f1 implement #1)".to_string(),
            nth,
        };
        let awaited = |nth| Do::Await {
            session: "implementer".to_string(),
            marker: "(flow f1 implement #1)".to_string(),
            nth,
        };
        assert_eq!(next(&flow), Some(heard(1)));
        // Answered, it is no longer stopped, and is answered no more.
        flow.take_in(&answered("implement"));
        assert_eq!(flow.places()[0].stopped(), None);
        assert!(flow.places()[0].answered());
        assert_eq!(next(&flow), Some(awaited(1)));
        flow.take_in(&answered("implement"));
        assert_eq!(next(&flow), Some(awaited(1)));
        // (It was answered in two messages.)
        flow.take_in(&ended_by(
            "implement",
            "on the branch you named, committed",
            3,
        ));
        assert_eq!(flow.places()[0].stopped(), None);
        let Some(Do::Decide(question)) = next(&flow) else {
            panic!("the turn's end is not to be told: {:?}", flow.next());
        };
        assert_eq!(question.state["said"], "on the branch you named, committed");
        // Told to have asked again, it stops again, and is awaited again.
        let asked = flow.decided("implement", ASKS, 0.99, 0.8);
        flow.take_in(&asked);
        assert_eq!(next(&flow), Some(heard(3)));
        flow.take_in(&answered("implement"));
        assert_eq!(next(&flow), Some(awaited(3)));
        flow.take_in(&ended("implement", "committed"));
        let moved = flow.decided("implement", DONE, 0.95, 0.8);
        flow.take_in(&moved);
        assert_eq!(at(&flow), ["review"]);
        assert_eq!(flow.runs("implement"), 1);
    }

    #[test]
    fn a_flow_that_failed_awaits_nothing() {
        let mut flow = deciding();
        let failed = flow.decided("implement", "pass", 0.99, 0.8);
        flow.take_in(&failed);
        assert_eq!(flow.next(), []);
        flow.take_in(&ended("implement", "anything"));
        std::assert_matches!(flow.places()[0].stopped(), Some(Why::Failed { .. }));
    }

    #[test]
    fn the_unforeseen_stops_the_flow() {
        let record = deciding().decided("implement", UNEXPECTED, 0.99, 0.8);
        assert_eq!(record, stopped("implement", Why::Unexpected));
    }

    #[test]
    fn an_end_not_told_surely_stops_the_flow() {
        let record = deciding().decided("implement", DONE, 0.6, 0.8);
        let unsure = Why::Unsure {
            outcome: DONE.to_string(),
            confidence: 0.6,
        };
        assert_eq!(record, stopped("implement", unsure));
    }

    #[test]
    fn an_end_the_step_has_not_stops_the_flow() {
        let record = deciding().decided("implement", "pass", 0.99, 0.8);
        std::assert_matches!(
            record,
            Record::Stopped {
                why: Why::Failed { .. },
                ..
            }
        );
    }

    #[test]
    fn steps_started_side_by_side_are_under_way_at_once() {
        let mut flow = started_as(SIDE_BY_SIDE, "");
        run(&mut flow, "front first, then back", DONE);
        assert_eq!(at(&flow), ["front", "back"]);
        let entering: Vec<String> = flow.next().into_iter().map(|(step, _)| step).collect();
        assert_eq!(entering, ["front", "back"]);
        // Each is asked with what the step that started them ended with.
        for step in ["front", "back"] {
            enter(&mut flow, step);
            let Some(Do::Ask { prompt, .. }) = next_at(&flow, step) else {
                panic!("`{step}` is not asked");
            };
            assert!(
                prompt.contains("What the step before ended with:\n\nfront first, then back"),
                "{prompt}"
            );
        }
    }

    #[test]
    fn a_join_step_waits_for_every_step_side_by_side_to_come_to_it() {
        let mut flow = started_as(SIDE_BY_SIDE, "");
        run(&mut flow, "", DONE);
        run_at(&mut flow, "front", "the front is changed", DONE);
        // `front` has come to `merge`, which waits for `back`.
        assert_eq!(at(&flow), ["merge", "back"]);
        assert!(flow.places()[0].joining());
        assert_eq!(next_at(&flow, "merge"), None);
        // `back` goes round within its own steps meanwhile.
        run_at(&mut flow, "back", "half of it", "more");
        assert_eq!(at(&flow), ["merge", "back"]);
        run_at(&mut flow, "back", "the back is changed", "done");
        assert_eq!(at(&flow), ["merge"]);
        assert!(!flow.places()[0].joining());
        // It is asked with what each of them ended with.
        enter(&mut flow, "merge");
        let Some(Do::Ask { prompt, .. }) = next(&flow) else {
            panic!("`merge` is not asked");
        };
        assert!(
            prompt.contains(
                "What the steps before ended with:\n\n\
                 `front`:\n\nthe front is changed\n\n\
                 `back`:\n\nthe back is changed"
            ),
            "{prompt}"
        );
        flow.take_in(&ended("merge", "together"));
        let moved = flow.decided("merge", DONE, 0.95, 0.8);
        flow.take_in(&moved);
        assert!(flow.finished());
    }

    #[test]
    fn a_step_that_stops_leaves_those_beside_it_under_way() {
        let mut flow = started_as(SIDE_BY_SIDE, "");
        run(&mut flow, "", DONE);
        run_at(&mut flow, "front", "which colour?", ASKS);
        assert_eq!(flow.places()[0].stopped(), Some(&Why::Asks));
        std::assert_matches!(next_at(&flow, "front"), Some(Do::Hear { session, .. }) if session == "front");
        // `back` goes on to the `join` step, which waits.
        run_at(&mut flow, "back", "the back is changed", "done");
        assert_eq!(at(&flow), ["front", "merge"]);
        assert_eq!(next_at(&flow, "merge"), None);
        // Answered, `front` comes to it too.
        flow.take_in(&answered("front"));
        flow.take_in(&ended("front", "blue, then"));
        let moved = flow.decided("front", DONE, 0.95, 0.8);
        flow.take_in(&moved);
        assert_eq!(at(&flow), ["merge"]);
        std::assert_matches!(next(&flow), Some(Do::Note(Record::Prompted { .. })));
    }

    #[test]
    fn a_step_that_failed_leaves_those_beside_it_under_way() {
        let mut flow = started_as(SIDE_BY_SIDE, "");
        run(&mut flow, "", DONE);
        enter(&mut flow, "front");
        let failed = Why::Failed {
            error: "the session ended".to_string(),
        };
        flow.take_in(&stopped("front", failed));
        let under_way: Vec<String> = flow.next().into_iter().map(|(step, _)| step).collect();
        assert_eq!(under_way, ["back"]);
        run_at(&mut flow, "back", "", "done");
        // Nothing more is to be done: the flow does not finish.
        assert_eq!(flow.next(), []);
        assert!(!flow.finished());
    }

    #[test]
    fn a_flow_is_what_its_records_tell_of() {
        let mut flow = started_as(SIDE_BY_SIDE, "add a flag");
        let definition = flow.definition().clone();
        let mut records = vec![Record::Started {
            definition,
            request: "add a flag".to_string(),
            directory: "/work".to_string(),
            kept: Declared::new(),
            upstream: None,
        }];
        records.extend(run(&mut flow, "planned", DONE));
        records.push(Record::Session {
            name: "back".to_string(),
            id: "s2".to_string(),
            route: Some(Routed {
                name: "hard".to_string(),
                by: By::Picked,
                why: None,
            }),
        });
        records.push(Record::Prompted {
            step: "back".to_string(),
        });
        // Each as a line of JSON, as a log keeps them.
        let kept: Vec<Record> = (records.iter())
            .map(|record| serde_json::to_string(record).expect("as JSON"))
            .map(|line| serde_json::from_str(&line).expect("a record"))
            .collect();
        assert_eq!(kept, records);
        let read = Flow::read("f1", kept).expect("a flow");
        assert_eq!(at(&read), ["front", "back"]);
        assert_eq!(read.session("back"), Some("s2"));
        assert_eq!(read.route("back").map(|route| route.by), Some(By::Picked));
        assert_eq!(read.route("lead"), None);
        std::assert_matches!(next_at(&read, "front"), Some(Do::Note(_)));
        let Some(Do::Ask { prompt, .. }) = next_at(&read, "back") else {
            panic!("`back` is not asked");
        };
        assert!(prompt.contains("planned"), "{prompt}");
    }

    #[test]
    fn a_flows_own_sessions_are_open_until_they_have_ended() {
        let mut flow = started("");
        let session = |name: &str, id: &str| Record::Session {
            name: name.to_string(),
            id: id.to_string(),
            route: None,
        };
        flow.take_in(&session("implementer", "s1"));
        flow.take_in(&session("reviewer", "s2"));
        // (One kept across flows is none of its own.)
        flow.take_in(&session("owner", "s3"));
        let named = |name: &str, id: &str| (name.to_string(), id.to_string());
        assert_eq!(
            flow.open(),
            [named("implementer", "s1"), named("reviewer", "s2")]
        );
        flow.take_in(&Record::Closed {
            name: "implementer".to_string(),
        });
        assert_eq!(flow.open(), [named("reviewer", "s2")]);
    }

    #[test]
    fn records_that_begin_with_no_start_tell_of_no_flow() {
        let read = Flow::read("f1", [ended("implement", "")]);
        assert!(read.is_err());
    }
}

//! A flow being carried out: what happened to it, a record each, and what
//! is to be done next.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::definition::Definition;

/// How the turn of a step with no `on` ends when nothing keeps the flow
/// from going on.
pub const DONE: &str = "done";
/// How any step's turn can end: the session stopped to ask.
pub const ASKS: &str = "asks";
/// How any step's turn can end: something the step did not foresee.
pub const UNEXPECTED: &str = "unexpected";

/// Something that happened to a flow. A flow is what its records fold
/// into ([`Flow::read`]): kept in order, they are all there is to keep of
/// it.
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
    },
    /// The session the definition names `name` was started, as `id`.
    Session { name: String, id: String },
    /// The step is run once more: its prompt is the session's to have.
    /// (Written before the prompt is sent, which is sent again if it is
    /// not in the session.)
    Prompted { step: String },
    /// The turn of the step under way ended, the session's last message
    /// being `said`; or, where the flow had stopped, a turn after the stop
    /// did, which is told again as the step's.
    Ended { said: String },
    /// The turn ended as `outcome`, and the flow went on to `to`, or
    /// ended where that is none.
    Moved {
        outcome: String,
        confidence: f64,
        to: Option<String>,
    },
    /// The flow stopped at the step under way.
    Stopped { why: Why },
}

/// Why a flow stopped. All but a failure leave the step's session to be
/// answered: the next turn of it that ends is told as the step's
/// ([`Do::Await`]).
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
    /// The session, or telling how its turn ended, failed.
    Failed { error: String },
}

/// Where a flow is.
#[derive(Clone, Debug, PartialEq)]
enum At {
    /// Come to a step, not yet run this time.
    Entering(String),
    /// The step's turn is under way, or about to be.
    Working(String),
    /// The step's turn has ended, and how is to be told.
    Deciding(String),
    Stopped {
        step: String,
        why: Why,
    },
    Finished,
}

/// What is to be done next for a flow.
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
    /// The flow stopped at a step whose session can be answered: the
    /// next turn of `session` the flow has not been told the end of is to
    /// be awaited, and what it says last is that turn's
    /// [`Record::Ended`]. The session's turns are counted from the one of
    /// the prompt that carries `marker`, the last the flow sent it, which
    /// is turn 0: the one awaited is turn `turn`.
    Await {
        session: String,
        marker: String,
        turn: usize,
    },
    /// Nothing: the flow failed, or finished.
    Rest,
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
    /// The sessions started, by their names in the definition.
    sessions: BTreeMap<String, String>,
    /// How many times each step has been run.
    runs: BTreeMap<String, u32>,
    /// What the last turn that ended ended with.
    said: Option<String>,
    /// The last prompt sent to each session, by the session's name: its
    /// marker, and how many of the session's turns from that prompt's on
    /// the flow has been told the end of.
    asked: BTreeMap<String, (String, usize)>,
    at: At,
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
        }) = records.next()
        else {
            return Err(format!("the flow {id} has no record of its start"));
        };
        definition.check()?;
        let mut flow = Self {
            id: id.to_string(),
            at: At::Entering(definition.start.clone()),
            definition,
            request,
            directory,
            sessions: BTreeMap::new(),
            runs: BTreeMap::new(),
            said: None,
            asked: BTreeMap::new(),
        };
        for record in records {
            flow.take_in(&record);
        }
        Ok(flow)
    }

    /// Takes in what happened. A record that does not follow from where
    /// the flow is leaves it there.
    pub fn take_in(&mut self, record: &Record) {
        match (record, &self.at) {
            (Record::Session { name, id }, _) => {
                self.sessions.insert(name.clone(), id.clone());
            }
            (Record::Prompted { step }, At::Entering(at)) if step == at => {
                *self.runs.entry(step.clone()).or_default() += 1;
                let session = self.definition.steps[step].session.clone();
                self.asked.insert(session, (self.marker(step), 0));
                self.at = At::Working(step.clone());
            }
            (Record::Ended { said }, At::Working(step)) => {
                self.said = Some(said.clone());
                let step = step.clone();
                self.told(&step);
                self.at = At::Deciding(step);
            }
            (Record::Moved { to, .. }, At::Deciding(_)) => {
                self.at = match to {
                    Some(step) => At::Entering(step.clone()),
                    None => At::Finished,
                };
            }
            (Record::Ended { said }, At::Stopped { step, why })
                if !matches!(why, Why::Failed { .. }) =>
            {
                self.said = Some(said.clone());
                let step = step.clone();
                self.told(&step);
                self.at = At::Deciding(step);
            }
            (
                Record::Stopped { why },
                At::Entering(step)
                | At::Working(step)
                | At::Deciding(step)
                | At::Stopped { step, .. },
            ) => {
                self.at = At::Stopped {
                    step: step.clone(),
                    why: why.clone(),
                };
            }
            _ => {}
        }
    }

    /// The flow has been told the end of one more turn of the session of
    /// `step`.
    fn told(&mut self, step: &str) {
        let session = &self.definition.steps[step].session;
        if let Some((_, told)) = self.asked.get_mut(session) {
            *told += 1;
        }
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

    /// The session started for the definition's `name`, if one was.
    pub fn session(&self, name: &str) -> Option<&str> {
        self.sessions.get(name).map(String::as_str)
    }

    /// The step it is at; none once it has finished.
    pub fn step(&self) -> Option<&str> {
        match &self.at {
            At::Entering(step) | At::Working(step) | At::Deciding(step) => Some(step),
            At::Stopped { step, .. } => Some(step),
            At::Finished => None,
        }
    }

    /// Why it stopped, where it has.
    pub fn stopped(&self) -> Option<&Why> {
        match &self.at {
            At::Stopped { why, .. } => Some(why),
            _ => None,
        }
    }

    pub fn finished(&self) -> bool {
        self.at == At::Finished
    }

    /// What the last turn that ended ended with.
    pub fn said(&self) -> Option<&str> {
        self.said.as_deref()
    }

    /// How many times `step` has been run.
    pub fn runs(&self, step: &str) -> u32 {
        self.runs.get(step).copied().unwrap_or_default()
    }

    /// What is to be done next.
    pub fn next(&self) -> Do {
        match &self.at {
            At::Entering(step) => {
                let used_up =
                    (self.definition.steps[step].max).is_some_and(|max| self.runs(step) >= max);
                Do::Note(match used_up {
                    true => Record::Stopped { why: Why::Max },
                    false => Record::Prompted { step: step.clone() },
                })
            }
            At::Working(step) => {
                let marker = self.marker(step);
                Do::Ask {
                    session: self.definition.steps[step].session.clone(),
                    prompt: self.prompt(step, &marker),
                    marker,
                }
            }
            At::Deciding(step) => Do::Decide(self.question(step)),
            At::Stopped {
                why: Why::Failed { .. },
                ..
            }
            | At::Finished => Do::Rest,
            At::Stopped { step, .. } => {
                let session = self.definition.steps[step].session.clone();
                match self.asked.get(&session).cloned() {
                    Some((marker, turn)) => Do::Await {
                        session,
                        marker,
                        turn,
                    },
                    // (A session never asked has no turn to await.)
                    None => Do::Rest,
                }
            }
        }
    }

    /// The line that ends the prompt of `step` as it is run this time:
    /// what tells the prompt apart in the session.
    fn marker(&self, step: &str) -> String {
        format!("(flow {} {step} #{})", self.id, self.runs(step))
    }

    /// What the session of `step` is asked: what was asked of the flow,
    /// the step's own prompt, and what the turn before ended with.
    fn prompt(&self, step: &str, marker: &str) -> String {
        let mut parts = Vec::new();
        if !self.request.trim().is_empty() {
            parts.push(format!(
                "What the flow was asked:\n\n{}",
                self.request.trim()
            ));
        }
        parts.push(format!(
            "This step:\n\n{}",
            self.definition.steps[step].prompt.trim()
        ));
        if let Some(said) = self.said.as_deref().filter(|said| !said.trim().is_empty()) {
            parts.push(format!(
                "What the step before ended with:\n\n{}",
                said.trim()
            ));
        }
        parts.push(marker.to_string());
        parts.join("\n\n")
    }

    /// The ways the turn of `step` can end, each with what tells it: the
    /// step's own, and the two every step has.
    fn question(&self, step: &str) -> Question {
        let step = &self.definition.steps[step];
        let mut criteria: BTreeMap<String, String> = (step.on.iter())
            .map(|(name, outcome)| (name.clone(), outcome.when.clone()))
            .collect();
        if criteria.is_empty() {
            criteria.insert(
                DONE.to_string(),
                "The session did what the step asked of it.".to_string(),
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
            "Something the step did not foresee happened, and the session stopped without \
             doing what it was asked."
                .to_string(),
        );
        Question {
            instructions: "A session was asked to do one step of a flow, and its turn has \
                           ended. Tell how the turn ended from what the session said last."
                .to_string(),
            state: json!({
                "request": self.request,
                "step": step.prompt,
                "said": self.said.as_deref().unwrap_or_default(),
            }),
            criteria,
        }
    }

    /// The record of the turn under way having been told to end as
    /// `outcome`, that sure (`confidence`, of 1): the flow goes on where
    /// that is one of the step's own and at least as sure as `threshold`,
    /// and stops otherwise.
    pub fn decided(&self, outcome: &str, confidence: f64, threshold: f64) -> Record {
        let At::Deciding(step) = &self.at else {
            return Record::Stopped {
                why: Why::Failed {
                    error: "no turn's end was to be told".to_string(),
                },
            };
        };
        let step = &self.definition.steps[step];
        let to = match step.on.get(outcome) {
            Some(own) => Some(own.next.clone()),
            None if step.on.is_empty() && outcome == DONE => Some(step.next.clone()),
            None => None,
        };
        let why = match (outcome, to) {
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
                    outcome: outcome.to_string(),
                    confidence,
                    to,
                };
            }
        };
        Record::Stopped { why }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::definition::tests::REVIEWED;

    fn started(request: &str) -> Flow {
        let definition = Definition::from_toml(REVIEWED).expect("the flow");
        Flow::read(
            "f1",
            [Record::Started {
                definition,
                request: request.to_string(),
                directory: "/work".to_string(),
            }],
        )
        .expect("a flow")
    }

    /// Runs the step the flow is at: its turn ends with `said` and is told
    /// to end as `outcome`, surely. The records made, in order.
    fn run(flow: &mut Flow, said: &str, outcome: &str) -> Vec<Record> {
        let mut made = Vec::new();
        let mut note = |flow: &mut Flow, record: Record| {
            flow.take_in(&record);
            made.push(record);
        };
        let Do::Note(entered) = flow.next() else {
            panic!("the flow is not at a step to enter: {:?}", flow.next());
        };
        let stopped = matches!(entered, Record::Stopped { .. });
        note(flow, entered);
        if stopped {
            return made;
        }
        std::assert_matches!(flow.next(), Do::Ask { .. });
        note(
            flow,
            Record::Ended {
                said: said.to_string(),
            },
        );
        std::assert_matches!(flow.next(), Do::Decide(_));
        let decided = flow.decided(outcome, 0.95, 0.8);
        note(flow, decided);
        made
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
            passed.push(flow.step().expect("a step").to_string());
            run(&mut flow, said, outcome);
        }
        assert_eq!(
            passed,
            ["implement", "review", "fix", "review", "gate", "land"]
        );
        assert!(flow.finished());
        assert_eq!(flow.next(), Do::Rest);
        assert_eq!(flow.runs("review"), 2);
    }

    #[test]
    fn a_step_is_asked_with_the_request_its_prompt_and_what_came_before() {
        let mut flow = started("add a flag");
        run(&mut flow, "committed on branch x", DONE);
        let Do::Note(entered) = flow.next() else {
            panic!("not entering");
        };
        flow.take_in(&entered);
        let Do::Ask {
            session,
            marker,
            prompt,
        } = flow.next()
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
    fn a_step_run_again_is_told_apart_from_the_time_before() {
        let mut flow = started("");
        for (said, outcome) in [("", DONE), ("", "findings"), ("", DONE)] {
            run(&mut flow, said, outcome);
        }
        let Do::Note(entered) = flow.next() else {
            panic!("not entering");
        };
        flow.take_in(&entered);
        std::assert_matches!(
            flow.next(),
            Do::Ask { marker, .. } if marker == "(flow f1 review #2)"
        );
    }

    #[test]
    fn the_end_of_a_turn_is_told_among_the_steps_own_and_every_steps() {
        let mut flow = started("add a flag");
        run(&mut flow, "committed", DONE);
        for record in [
            Record::Prompted {
                step: "review".to_string(),
            },
            Record::Ended {
                said: "looks right".to_string(),
            },
        ] {
            flow.take_in(&record);
        }
        let Do::Decide(question) = flow.next() else {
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
        let Do::Note(entered) = flow.next() else {
            panic!("not entering");
        };
        flow.take_in(&entered);
        flow.take_in(&Record::Ended {
            said: String::new(),
        });
        let Do::Decide(question) = flow.next() else {
            panic!("not deciding");
        };
        let names: Vec<&str> = question.criteria.keys().map(String::as_str).collect();
        assert_eq!(names, ["asks", "done", "unexpected"]);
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
        assert_eq!(flow.step(), Some("fix"));
        let made = run(&mut flow, "", DONE);
        assert_eq!(made, [Record::Stopped { why: Why::Max }]);
        assert_eq!(flow.stopped(), Some(&Why::Max));
        assert_eq!(flow.step(), Some("fix"));
        // What its session does next, once it has been answered, is the
        // step's turn.
        let awaited = Do::Await {
            session: "implementer".to_string(),
            marker: "(flow f1 fix #3)".to_string(),
            turn: 1,
        };
        assert_eq!(flow.next(), awaited);
        flow.take_in(&Record::Ended {
            said: "fixed by hand".to_string(),
        });
        let moved = flow.decided(DONE, 0.95, 0.8);
        flow.take_in(&moved);
        assert_eq!(flow.step(), Some("review"));
        assert_eq!(flow.runs("fix"), 3);
    }

    /// The flow at the end of its first step's turn.
    fn deciding() -> Flow {
        let mut flow = started("");
        let Do::Note(entered) = flow.next() else {
            panic!("not entering");
        };
        flow.take_in(&entered);
        flow.take_in(&Record::Ended {
            said: "which branch?".to_string(),
        });
        flow
    }

    #[test]
    fn a_session_that_asks_stops_the_flow() {
        let flow = deciding();
        let record = flow.decided(ASKS, 0.99, 0.8);
        assert_eq!(record, Record::Stopped { why: Why::Asks });
    }

    #[test]
    fn a_stopped_flows_session_answered_has_its_next_turn_told_as_the_steps() {
        let mut flow = deciding();
        let stopped = flow.decided(ASKS, 0.99, 0.8);
        flow.take_in(&stopped);
        let awaited = |turn| Do::Await {
            session: "implementer".to_string(),
            marker: "(flow f1 implement #1)".to_string(),
            turn,
        };
        assert_eq!(flow.next(), awaited(1));
        flow.take_in(&Record::Ended {
            said: "on the branch you named, committed".to_string(),
        });
        assert_eq!(flow.stopped(), None);
        let Do::Decide(question) = flow.next() else {
            panic!("the turn's end is not to be told: {:?}", flow.next());
        };
        assert_eq!(question.state["said"], "on the branch you named, committed");
        // Told to have asked again, it stops again, and is awaited again.
        let stopped = flow.decided(ASKS, 0.99, 0.8);
        flow.take_in(&stopped);
        assert_eq!(flow.next(), awaited(2));
        flow.take_in(&Record::Ended {
            said: "committed".to_string(),
        });
        let moved = flow.decided(DONE, 0.95, 0.8);
        flow.take_in(&moved);
        assert_eq!(flow.step(), Some("review"));
        assert_eq!(flow.runs("implement"), 1);
    }

    #[test]
    fn a_flow_that_failed_awaits_nothing() {
        let mut flow = deciding();
        let failed = flow.decided("pass", 0.99, 0.8);
        flow.take_in(&failed);
        assert_eq!(flow.next(), Do::Rest);
        flow.take_in(&Record::Ended {
            said: "anything".to_string(),
        });
        std::assert_matches!(flow.stopped(), Some(Why::Failed { .. }));
    }

    #[test]
    fn the_unforeseen_stops_the_flow() {
        let record = deciding().decided(UNEXPECTED, 0.99, 0.8);
        assert_eq!(
            record,
            Record::Stopped {
                why: Why::Unexpected
            }
        );
    }

    #[test]
    fn an_end_not_told_surely_stops_the_flow() {
        let record = deciding().decided(DONE, 0.6, 0.8);
        assert_eq!(
            record,
            Record::Stopped {
                why: Why::Unsure {
                    outcome: DONE.to_string(),
                    confidence: 0.6
                }
            }
        );
    }

    #[test]
    fn an_end_the_step_has_not_stops_the_flow() {
        let record = deciding().decided("pass", 0.99, 0.8);
        std::assert_matches!(
            record,
            Record::Stopped {
                why: Why::Failed { .. }
            }
        );
    }

    #[test]
    fn a_flow_is_what_its_records_tell_of() {
        let mut flow = started("add a flag");
        let definition = flow.definition().clone();
        let mut records = vec![Record::Started {
            definition,
            request: "add a flag".to_string(),
            directory: "/work".to_string(),
        }];
        records.extend(run(&mut flow, "committed", DONE));
        records.push(Record::Session {
            name: "reviewer".to_string(),
            id: "s2".to_string(),
        });
        records.push(Record::Prompted {
            step: "review".to_string(),
        });
        // Each as a line of JSON, as a log keeps them.
        let kept: Vec<Record> = (records.iter())
            .map(|record| serde_json::to_string(record).expect("as JSON"))
            .map(|line| serde_json::from_str(&line).expect("a record"))
            .collect();
        assert_eq!(kept, records);
        let read = Flow::read("f1", kept).expect("a flow");
        assert_eq!(read.step(), Some("review"));
        assert_eq!(read.session("reviewer"), Some("s2"));
        assert_eq!(read.said(), Some("committed"));
        std::assert_matches!(read.next(), Do::Ask { .. });
    }

    #[test]
    fn records_that_begin_with_no_start_tell_of_no_flow() {
        let read = Flow::read(
            "f1",
            [Record::Ended {
                said: String::new(),
            }],
        );
        assert!(read.is_err());
    }
}

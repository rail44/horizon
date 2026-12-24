//! The turn-continuation check (docs/agent-oikit-runtime-design.md, "judge
//! と承認の方針"): when the model ends its turn with a plain reply, the
//! decision model is asked who acts next, the person or the model. When it
//! is the model, clearly (a probability of at least [`THRESHOLD`]), the
//! turn goes on with a message saying to continue, at most
//! [`MAX_CONTINUATIONS`] times a turn.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use anyhow::Result;
use async_trait::async_trait;
use oi_kit_agent::operation::{
    Emitter, Operation, OperationResult, applied, ends_turn, not_applicable, yielded_with,
};
use oi_kit_provider_types::conversation::Conversation;
use oi_kit_provider_types::conversation::message::{Message, MessageContent};
use rmcp::model::Role;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::decision::{Answer, Decisions, Question, Request};
use crate::parts::{Set, Setting, SettingValue, Settings};
use crate::record::{Folded, Record, State, fold};
use crate::text::cut;
use crate::tools::jobs;

const NAME: &str = "continuation";
/// The note a continuation's message carries.
const NOTE: &str = "continue";
/// The probability of `model` at which the turn goes on.
pub(crate) const THRESHOLD: f64 = 0.8;
/// How long the check waits for its answer.
const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
/// How many times one turn goes on.
pub(crate) const MAX_CONTINUATIONS: usize = 3;
/// The characters of the request and of the reply the question is asked
/// about.
const TEXT_LIMIT: usize = 16_000;

const QUESTION: &str = "next_speaker";
const USER: &str = "user";
const MODEL: &str = "model";
const USER_CRITERION: &str = "The user should act next: the reply ends with a direct question, \
     needs a decision, access, or information only the user can give, or reports the request \
     complete.";
const MODEL_CRITERION: &str = "The assistant should act next: the reply states an immediate \
     next action the assistant itself will take (including a tool call it describes but did not \
     make), or is clearly incomplete against the request.";
const INSTRUCTIONS: &str = "Decide who should act next, given the user's request and the \
     assistant's latest reply. Answer user when the reply ends with a direct question, needs a \
     decision, access, or information only the user can give, or reports the request complete. \
     Answer model when the reply states an immediate next action the assistant itself will take \
     (including a tool call it describes but did not make), or is clearly incomplete against the \
     request. When in doubt, answer user.";

/// The message a continued turn goes on with.
pub(crate) const PROMPT: &str = "Your previous reply announced a next step without taking it. \
     Continue the work. End the turn only when the request is complete or you need something \
     only the user can give (a decision, access, or information).";

/// The setting of the check.
pub(crate) const SETTING: &str = "continuation";

/// Whether the check runs for the session of `folded`: only with a
/// decision model (`judging`), and then unless its record turned it off.
pub(crate) fn on(folded: &Folded, judging: bool) -> bool {
    judging
        && (folded.options.get(SETTING))
            .and_then(Value::as_bool)
            .unwrap_or(true)
}

/// The check as a session's setting, when there is a decision model.
pub(crate) struct Toggle {
    pub(crate) judging: bool,
}

impl Settings for Toggle {
    fn settings(&self, folded: &Folded) -> Vec<Setting> {
        if !self.judging {
            return Vec::new();
        }
        vec![Setting {
            id: SETTING,
            name: "Continue the turn",
            description: Some(
                "When a reply announces a next step without taking it, ask the decision model \
                 whether to go on",
            ),
            mode: false,
            value: SettingValue::Toggle(on(folded, self.judging)),
        }]
    }

    fn set(&self, id: &str, set: Set<'_>) -> Option<Result<Value, String>> {
        if !self.judging || id != SETTING {
            return None;
        }
        Some(match set {
            Set::Bool(value) => Ok(Value::Bool(value)),
            _ => Err(format!("`{id}` takes a boolean")),
        })
    }
}

/// What the check decided at the end of a reply, as the record keeps it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Verdict {
    pub(crate) model: String,
    pub(crate) next_speaker: Option<String>,
    pub(crate) model_probability: Option<f64>,
    pub(crate) threshold: f64,
    pub(crate) continued: bool,
    pub(crate) continuations_so_far: usize,
    pub(crate) error: Option<String>,
    pub(crate) latency_ms: u64,
}

/// The check over a decision model.
pub(crate) struct Continuation {
    decisions: Arc<Decisions>,
    record: Option<Record>,
}

impl Continuation {
    pub(crate) fn new(decisions: Arc<Decisions>) -> Self {
        Self {
            decisions,
            record: None,
        }
    }

    /// The session's record, read when the check runs so that background
    /// work started or ended during the turn is seen.
    pub(crate) fn with_record(mut self, record: Record) -> Self {
        self.record = Some(record);
        self
    }
}

/// Whether `folded` says the session waits for background work it started:
/// a job or a task child that has started and not ended.
pub(crate) fn waiting_for_background(folded: &Folded) -> bool {
    let (jobs, tasks) = jobs::recorded(folded);
    !jobs.is_empty() || !tasks.is_empty()
}

#[async_trait]
impl<S, E> Operation<S, E> for Continuation
where
    S: Send + Sync + 'static,
    E: From<Message> + From<State> + Send + 'static,
{
    fn name(&self) -> &'static str {
        NAME
    }

    async fn run(
        &self,
        _session: &S,
        conversation: &Conversation,
        emit: &Emitter,
    ) -> Result<OperationResult<E>> {
        let messages = conversation.messages();
        if !ends_turn(messages) {
            return not_applicable();
        }
        let Some(turn) = turn(messages) else {
            return not_applicable();
        };
        let reply = messages
            .last()
            .map(Message::as_concat_text)
            .unwrap_or_default();
        // A reply with no text ends the turn. A decided reply is followed
        // by the check's own marker, so the turn does not end on it again.
        if reply.trim().is_empty() {
            return not_applicable();
        }
        // A reply that ends the turn to wait for background work it started
        // is the turn ending as it should: do not ask the model to go on.
        let waiting = self.record.as_ref().is_some_and(|record| {
            record
                .lines()
                .is_ok_and(|lines| waiting_for_background(&fold(&lines)))
        });
        if waiting {
            return not_applicable();
        }
        let so_far = continuations(turn);
        let request = turn
            .first()
            .map(Message::as_concat_text)
            .unwrap_or_default();
        let calls = (turn.iter())
            .flat_map(|message| &message.content)
            .filter(|content| matches!(content, MessageContent::ToolRequest(_)))
            .count();
        let started = Instant::now();
        let question = question(&self.decisions.model, &request, &reply, calls, so_far);
        let asked = tokio::select! {
            asked = tokio::time::timeout(TIMEOUT, self.decisions.ask(&question)) => {
                asked.unwrap_or_else(|_| Err("the decision model did not answer in time".into()))
            }
            () = emit.cancel_token().cancelled() => return not_applicable(),
        };
        let (next_speaker, model_probability, error) = match asked {
            Ok(response) => match response.answers.get(QUESTION) {
                Some(Answer::Choice {
                    choice,
                    probabilities,
                    ..
                }) => (
                    Some(choice.clone()),
                    probabilities.get(MODEL).copied(),
                    None,
                ),
                _ => (
                    None,
                    None,
                    Some("the answer has no next speaker".to_string()),
                ),
            },
            Err(why) => (None, None, Some(why)),
        };
        let continued = so_far < MAX_CONTINUATIONS
            && next_speaker.as_deref() == Some(MODEL)
            && model_probability.is_some_and(|probability| probability >= THRESHOLD);
        let verdict = Verdict {
            model: self.decisions.model.clone(),
            next_speaker,
            model_probability,
            threshold: THRESHOLD,
            continued,
            continuations_so_far: so_far,
            error,
            latency_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        };
        let mut effects = vec![E::from(State::of(NAME, &verdict))];
        if continued {
            let mut message = Message::user().with_text(PROMPT);
            (message.metadata).set_operation_note(NAME, NOTE, Value::Bool(true));
            effects.push(E::from(
                emit.message(message.with_generated_id_if_missing()),
            ));
        } else {
            // The reply is decided: the check is not asked about it again.
            let mut seen = Message::user().with_visibility(false, false);
            (seen.metadata).set_operation_note(NAME, NOTE, Value::Bool(false));
            effects.push(E::from(seen.with_generated_id_if_missing()));
            return yielded_with(effects);
        }
        applied(effects)
    }
}

/// The messages of the turn: from the person's last own prompt on.
fn turn(messages: &[Message]) -> Option<&[Message]> {
    let start = messages.iter().rposition(|message| {
        message.role == Role::User
            && message.is_user_visible()
            && !message.is_tool_response()
            && note(message).is_none()
            && !message.as_concat_text().trim().is_empty()
    })?;
    Some(&messages[start..])
}

fn note(message: &Message) -> Option<&Value> {
    message.metadata.operation_note(NAME, NOTE)
}

/// How many times the turn went on.
fn continuations(turn: &[Message]) -> usize {
    (turn.iter())
        .filter(|message| note(message) == Some(&Value::Bool(true)))
        .count()
}

fn question(model: &str, request: &str, reply: &str, calls: usize, so_far: usize) -> Request {
    let head = cut(request, TEXT_LIMIT).0;
    let count = reply.chars().count();
    let tail: String = reply
        .chars()
        .skip(count.saturating_sub(TEXT_LIMIT))
        .collect();
    Request {
        model: model.to_string(),
        state: json!({
            "user_request": head,
            "assistant_reply": tail,
            "tool_calls_in_turn": calls,
            "harness_continuations_so_far": so_far,
        }),
        questions: HashMap::from([(
            QUESTION.to_string(),
            Question::Choice {
                instructions: INSTRUCTIONS.to_string(),
                criteria: HashMap::from([
                    (USER.to_string(), USER_CRITERION.to_string()),
                    (MODEL.to_string(), MODEL_CRITERION.to_string()),
                ]),
            },
        )]),
    }
}

/// Its step for `turn`: when there is a decision model, the check is on,
/// and the session is not a task's child, which does not go on past a
/// reply of its own.
pub(crate) fn step<'a>(turn: &crate::assembly::Turn<'a>) -> Option<crate::assembly::TurnStep<'a>> {
    let decisions = turn.run.decisions.clone()?;
    if !on(&turn.folded, true) || turn.is_child() {
        return None;
    }
    Some(oi_kit_agent::machine::Step::Operation(Arc::new(
        Continuation::new(decisions).with_record(turn.store.record.clone()),
    )))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use tokio_util::sync::CancellationToken;

    use super::*;
    use crate::record::{Entry, Record, State, fold};
    use crate::tools::jobs::Kept;
    use crate::turn::Effect;

    fn record_with_jobs(dir: &Path, kept: &[Kept]) -> Record {
        let record = Record::create(dir, "s", dir).unwrap();
        record
            .append([
                Entry::Message {
                    message: Message::user().with_text("run the gate").with_id("q"),
                },
                Entry::Message {
                    message: Message::assistant()
                        .with_text(
                            "The gate is running in the background; I'll report once it finishes.",
                        )
                        .with_id("a"),
                },
            ])
            .unwrap();
        for kept in kept {
            record.keep(State::of("jobs", kept)).unwrap();
        }
        record
    }

    #[test]
    fn a_job_or_task_child_that_has_not_ended_is_background_work_running() {
        let dir = tempfile::tempdir().unwrap();
        let job_started = Kept::JobStarted {
            job: "job_1".to_string(),
            command: "cargo test".to_string(),
            log: "/tmp/job_1.log".to_string(),
        };
        let job_ended = Kept::JobEnded {
            job: "job_1".to_string(),
            ending: None,
            stopped: false,
        };
        let task_started = Kept::TaskStarted {
            task: "child".to_string(),
            description: "check".to_string(),
        };
        let task_ended = Kept::TaskEnded {
            task: "child".to_string(),
            ending: None,
        };

        let record = record_with_jobs(dir.path(), &[job_started]);
        assert!(waiting_for_background(&fold(&record.lines().unwrap())));
        record.keep(State::of("jobs", &job_ended)).unwrap();
        assert!(!waiting_for_background(&fold(&record.lines().unwrap())));

        record.keep(State::of("jobs", &task_started)).unwrap();
        assert!(waiting_for_background(&fold(&record.lines().unwrap())));
        record.keep(State::of("jobs", &task_ended)).unwrap();
        assert!(!waiting_for_background(&fold(&record.lines().unwrap())));
    }

    #[tokio::test]
    async fn the_check_does_not_ask_the_decision_model_while_background_work_runs() {
        for kept in [
            Kept::JobStarted {
                job: "job_1".to_string(),
                command: "cargo test".to_string(),
                log: "/tmp/job_1.log".to_string(),
            },
            Kept::TaskStarted {
                task: "child".to_string(),
                description: "check".to_string(),
            },
        ] {
            let dir = tempfile::tempdir().unwrap();
            let record = record_with_jobs(dir.path(), &[kept]);
            let conversation = fold(&record.lines().unwrap()).conversation;
            let continuation =
                Continuation::new(Arc::new(Decisions::for_test())).with_record(record.clone());
            let (events, _heard) = tokio::sync::mpsc::unbounded_channel();
            let emit = Emitter::new(events, CancellationToken::new());
            let result: OperationResult<Effect> =
                continuation.run(&(), &conversation, &emit).await.unwrap();
            assert!(matches!(result, OperationResult::NotApplicable));
        }
    }
}

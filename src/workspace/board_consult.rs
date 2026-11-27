//! The board as a task session's client (board #117,
//! `docs/agent-sessions-on-demand-design.md`): it sends the task's session
//! what the owner wrote, starting the session with the board's
//! instructions when the task has none, and posts the session's answer to
//! the task's thread once its turn ends. Nobody answers the session's
//! approvals: the board refuses them, as a client with no person behind it
//! does.

use std::path::PathBuf;
use std::rc::Rc;

use horizon_shell_runtime::AgentCommand;
use horizon_ui::reactive_graph::traits::Update;
use horizon_ui::{Callable, Callback};
use horizon_workspace::{SessionId, SessionKind};

use super::{Shell, Starting};

/// A consultation whose answer has not come yet.
pub(super) struct Consultation {
    /// The project the task's board is of.
    root: PathBuf,
    task: u64,
    /// Where the session's frame stood when it was asked.
    since: usize,
}

/// The board's instructions for a task's session: the board-task skill,
/// and which task is its.
fn instructions(task: u64) -> String {
    let skill = horizon_board::agents::TASK_SKILL;
    // The skill's front matter is for a skill registry, not for the model.
    let body = (skill.strip_prefix("---"))
        .and_then(|rest| rest.split_once("\n---"))
        .map_or(skill, |(_, body)| body);
    format!(
        "{}\n\nYour task is #{task} on this project's board.",
        body.trim()
    )
}

impl Shell {
    /// Sends `text` to `task`'s session on the board of `root`: `session`
    /// when the task has one, else a new one bound to the task.
    pub fn consult_task(
        &self,
        root: Option<PathBuf>,
        task: u64,
        session: Option<SessionId>,
        text: String,
        failed: Callback<String>,
    ) {
        let Some(root) = root else {
            failed.run("the board has no project to start a session in".to_string());
            return;
        };
        let prompt = format!("Task #{task}.\n\n{text}");
        match session {
            Some(session) => self.consult_bound(root, task, session, prompt, failed),
            None => self.consult_new(root, task, prompt, failed),
        }
    }

    fn consult_bound(
        &self,
        root: PathBuf,
        task: u64,
        session: SessionId,
        prompt: String,
        failed: Callback<String>,
    ) {
        if self.kept().agents.borrow().contains_key(&session) {
            self.send_consultation(root, task, session, prompt);
            return;
        }
        let Some(find) = (self.kept().agent_runtime.as_ref()).map(|runtime| runtime.find.clone())
        else {
            failed.run("the agent runtime is not available".to_string());
            return;
        };
        self.in_background(
            move || find(session),
            move |shell, found| {
                let adopted = (found.ok().flatten())
                    .ok_or_else(|| "the task's session is not in the agent runtime".to_string())
                    .and_then(|running| shell.adopt_agent(running));
                match adopted {
                    Ok(()) => shell.send_consultation(root, task, session, prompt),
                    Err(error) => failed.run(error),
                }
            },
        );
    }

    fn consult_new(&self, root: PathBuf, task: u64, prompt: String, failed: Callback<String>) {
        let kept = self.kept();
        let Some(spawn) = kept.spawn_agent.as_ref() else {
            failed.run("this window starts no agent sessions".to_string());
            return;
        };
        let session = SessionId::new();
        self.model.update(|model| {
            model.register_detached_session(SessionKind::Agent, session);
            model.set_session_directory(session, root.clone());
        });
        let started = Rc::new(spawn(Starting {
            session,
            from: None,
            directory: Some(root.clone()),
            instructions: Some(instructions(task)),
            read_only_tools: false,
        }));
        kept.agents.borrow_mut().insert(session, started);
        kept.unnamed.borrow_mut().insert(session, Vec::new());
        // The task is bound to the session by the name the agent gives it.
        let bind_root = root.clone();
        let bind = Box::new(move |named: horizon_control::contract::EnvelopeBody| {
            if let horizon_control::contract::EnvelopeBody::Ok {
                session_id: Some(named),
            } = named
            {
                write_board(bind_root, move |store| {
                    Box::pin(async move { store.bind_session(task, &named).await.map(|_| ()) })
                });
            }
        });
        if let Err(bind) = self.answer_when_named(session, bind) {
            bind(horizon_control::contract::EnvelopeBody::Ok {
                session_id: Some(session.as_uuid().to_string()),
            });
        }
        self.send_consultation(root, task, session, prompt);
    }

    fn send_consultation(&self, root: PathBuf, task: u64, session: SessionId, prompt: String) {
        let kept = self.kept();
        let Some(agent) = kept.agents.borrow().get(&session).cloned() else {
            return;
        };
        let since = agent.frame_len();
        agent.send(AgentCommand::Prompt { text: prompt });
        kept.consultations
            .borrow_mut()
            .insert(session, Consultation { root, task, since });
    }

    /// Refuses the approvals the consulted sessions ask for, and posts the
    /// answer of each whose turn has ended to its task's thread. (Called
    /// after a layout.)
    pub(super) fn settle_consultations(&self) {
        let kept = self.kept();
        let mut answered = Vec::new();
        for (session, consultation) in kept.consultations.borrow().iter() {
            let Some(agent) = kept.agents.borrow().get(session).cloned() else {
                continue;
            };
            for identity in agent.pending_approvals() {
                agent.send(AgentCommand::Deny {
                    identity,
                    reason: Some(
                        "Nobody answers approvals for the board's task sessions.".to_string(),
                    ),
                });
            }
            if let Some(answer) = agent.answer_after(consultation.since) {
                answered.push((*session, answer));
            }
        }
        for (session, answer) in answered {
            let Some(consultation) = kept.consultations.borrow_mut().remove(&session) else {
                continue;
            };
            if answer.trim().is_empty() {
                continue;
            }
            let author = format!("session:{}", session.as_uuid());
            let task = consultation.task;
            write_board(consultation.root, move |store| {
                Box::pin(async move { store.comment(task, &author, &answer).await })
            });
        }
    }

    /// The consultation awaited from `was` is awaited from `is`, the name
    /// the agent gave the session.
    pub(super) fn rename_consultation(&self, was: SessionId, is: SessionId) {
        let kept = self.kept();
        let consultation = kept.consultations.borrow_mut().remove(&was);
        if let Some(consultation) = consultation {
            kept.consultations.borrow_mut().insert(is, consultation);
        }
    }
}

type BoardWrite = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<(), horizon_board::StoreError>> + Send>,
>;

/// Writes to the board of `root` off the UI thread; a failure is said on
/// stderr.
fn write_board(
    root: PathBuf,
    write: impl FnOnce(horizon_board::Store) -> BoardWrite + Send + 'static,
) {
    std::thread::spawn(move || {
        let done = horizon_board::Store::from_dir(&root)
            .map_err(|error| error.to_string())
            .and_then(|store| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|error| error.to_string())?
                    .block_on(write(store))
                    .map_err(|error| error.to_string())
            });
        if let Err(error) = done {
            eprintln!("horizon: the board could not be written: {error}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The board gives a task's session the board-task skill without its
    /// front matter, and names its task.
    #[test]
    fn a_tasks_session_is_told_the_board_task_skill_and_its_task() {
        let given = instructions(42);
        assert!(!given.starts_with("---"), "{given}");
        assert!(!given.contains("name: board-task"), "{given}");
        assert!(given.contains("worktree_enter"), "{given}");
        assert!(
            given.ends_with("Your task is #42 on this project's board."),
            "{given}"
        );
    }
}

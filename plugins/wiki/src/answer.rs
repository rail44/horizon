//! The wiki as its threads' agent client (board #117): a thread's owner
//! comments are handed to the thread's session, one at a time, and each
//! answer is written to the thread as the session's reply.
//!
//! The sessions are the agent extension's (`horizon-ext:agent/sessions`).
//!
//! It runs apart from the view, as a job (`horizon_ui::guest::job`): the
//! view starts `answer_thread` once it has written a comment, and
//! `settle_threads` when it shows a page, for what was left unanswered
//! when Horizon last stopped. Either goes on for as long as an answer is
//! awaited, whether a pane shows the page or not.
//!
//! A thread's session is started with only the agent's built-in tools that
//! change nothing, beside the wiki's own, and the thread role's text
//! (`agent::thread_instructions`) opens its first prompt; the agent names
//! it, and the store keeps the name with the thread.
//! Its approvals are not answered here: they wait in the workspace's
//! sessions, as any session's do.

use crate::wiki::horizon_ext::agent::sessions::{self, Session as AgentSession, SessionStart};
use horizon_wiki::annotation::{Agent, Annotation, markdown_body};
use horizon_wiki::thread::Thread;
use horizon_wiki::{Store, WikiError, agent};
use serde_json::Value;
use uuid::Uuid;

/// Answers what the owner has asked in the thread of `root` on page
/// `page` (its id) of the store at `store`.
pub async fn answer_thread(store: String, page: String, root: String) {
    if let Err(error) = answer(&Store::at(store), &page, &root).await {
        eprintln!("wiki: the thread {root} was not answered: {error}");
    }
}

/// Answers what is left unanswered on page `page` of the store at `store`.
pub async fn settle_threads(store: String, page: String) {
    let store = Store::at(store);
    let Ok(id) = Uuid::parse_str(&page) else {
        return;
    };
    let roots: Vec<String> = (store.threads(id).unwrap_or_default().iter())
        .filter(|thread| !agent::unanswered(thread).is_empty())
        .map(|thread| thread.root.id.clone())
        .collect();
    for root in roots {
        if let Err(error) = answer(&store, &page, &root).await {
            eprintln!("wiki: the thread {root} was not answered: {error}");
        }
    }
}

fn thread(store: &Store, page: Uuid, root: &str) -> Result<Thread, String> {
    (store.threads(page).map_err(|error| error.to_string())?)
        .into_iter()
        .find(|thread| thread.root.id == root)
        .ok_or_else(|| format!("page {page} has no thread {root}"))
}

/// The thread's session: the one the store names for it, else a new one,
/// and whether it was started here (a new session is told its role in its
/// first prompt; a resumed one has it in its history).
async fn session_of(store: &Store, root: &str) -> Result<(AgentSession, bool), String> {
    if let Some(id) = store.thread_session(root)
        && let Ok(Some(session)) = sessions::resume(id.clone()).await
    {
        return Ok((session, false));
    }
    let directory = (store.project())
        .ok_or("the wiki does not say which project it is of; open it from the project once")?;
    let session = sessions::start(SessionStart {
        agent: None,
        directory: directory.to_string_lossy().into_owned(),
        read_only_tools: true,
    })
    .await?;
    (store.record_thread_session(root, &session.id())).map_err(|error| error.to_string())?;
    Ok((session, true))
}

/// Takes in what the agent has sent.
fn read(seen: &mut Vec<Value>, messages: impl IntoIterator<Item = String>) {
    seen.extend((messages.into_iter()).filter_map(|message| serde_json::from_str(&message).ok()));
}

async fn answer(store: &Store, page: &str, root: &str) -> Result<(), String> {
    let page_id = Uuid::parse_str(page).map_err(|error| error.to_string())?;
    let name = store
        .page_name(page_id)
        .map_err(|error| error.to_string())?;
    if agent::unanswered(&thread(store, page_id, root)?).is_empty() {
        return Ok(());
    }
    let (session, new) = session_of(store, root).await?;
    // (Only the session's first prompt carries the role.)
    let mut opening = new;
    let session_id = Uuid::parse_str(&session.id()).map_err(|error| error.to_string())?;
    let mut seen = Vec::new();
    let (past, mut coming) = session.messages();
    read(&mut seen, past);
    loop {
        let thread = thread(store, page_id, root)?;
        let Some(asked) = agent::unanswered(&thread)
            .first()
            .map(|asked| (*asked).clone())
        else {
            return Ok(());
        };
        let _ = store.mark_replying(&asked.id, true);
        let mut answered = agent::answered(&seen, &asked.id);
        if !answered.asked {
            let prompt = match opening {
                true => agent::first_prompt(store, &name, &thread, &asked),
                false => agent::comment_prompt(store, &name, &thread, &asked),
            };
            opening = false;
            session.prompt(prompt).await?;
        }
        let text = loop {
            if let Some(text) = answered.answer {
                break text;
            }
            let Some(message) = coming.next().await else {
                return Err("the agent's session ended without an answer".to_string());
            };
            read(&mut seen, [message]);
            answered = agent::answered(&seen, &asked.id);
        };
        let _ = store.mark_replying(&asked.id, false);
        // A turn that gave nothing to say leaves the comment as it is.
        if text.trim().is_empty() {
            return Ok(());
        }
        write_reply(store, page_id, session_id, &asked, &text)?;
    }
}

/// Writes `text` as session `session`'s reply to `asked`; written once
/// however many times it is.
fn write_reply(
    store: &Store,
    page: Uuid,
    session: Uuid,
    asked: &Annotation,
    text: &str,
) -> Result<(), String> {
    let reply = Annotation::reply_with_id(
        agent::reply_id(session, &asked.id),
        &asked.id,
        Agent::session(session),
        markdown_body(text),
    );
    match store.append_annotation(page, &reply) {
        Ok(()) => Ok(()),
        Err(WikiError::Invalid(_))
            if (store.annotations(page))
                .is_ok_and(|all| all.iter().any(|known| known.id == reply.id)) =>
        {
            Ok(())
        }
        Err(error) => Err(error.to_string()),
    }
}

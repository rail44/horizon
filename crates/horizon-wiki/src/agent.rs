//! What the wiki gives agents, as plain data and functions: the page tools
//! (`horizon mcp wiki` serves them), the role text a thread's session is
//! told in its first prompt, the prompt that hands it a comment, how its
//! answer is read from what the agent sends (ACP JSON), and the id of the
//! reply written for it. The wiki extension is the threads' client
//! (`plugins/wiki`).

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::anchor::{Anchor, anchor};
use crate::annotation::{AgentType, Annotation, Quote, Target};
use crate::logical::LogicalText;
use crate::page::{Edit, body};
use crate::thread::Thread;
use crate::{Store, WikiError};

/// The namespace the wiki's derived ids are made in (UUID v5).
const NAMESPACE: Uuid = Uuid::from_u128(0x6f3c_2d5e_8a41_4b7f_9c0e_51d2_a7b8_3e64);

/// A stable id for `name`: the same name always gives the same id.
pub fn derived_id(name: &str) -> Uuid {
    Uuid::new_v5(&NAMESPACE, name.as_bytes())
}

/// The id of the reply recorded for answer `answer` of session `session`,
/// so a reply delivered twice is recorded once.
pub fn reply_id(session: Uuid, answer: &str) -> Uuid {
    derived_id(&format!("reply:{session}:{answer}"))
}

/// What a thread's session is told it does: the first part of
/// [`thread_instructions`].
pub const THREAD_ROLE_PROMPT: &str = "You answer the owner's comments on the project wiki: \
     human-facing pages, kept outside the repository, that describe the project's current \
     state. Each message names a page, the passage the comment is on, and the owner's \
     question or remark; later messages continue the same thread.\n\
     \n\
     Read the page with `wiki_read` and whatever code, docs or history the answer needs. Your \
     final message is posted to the thread as your reply, so make it the answer itself, in the \
     owner's language, citing files where they help. Do not narrate your steps.\n\
     \n\
     When the comment shows the page is wrong, unclear or missing something, fix the page with \
     `wiki_edit` (or `wiki_write` for a new page), following the `project-wiki` skill's page \
     format, and say in your reply what you changed. You cannot change the repository: when \
     the answer needs a code or docs change, describe it for the owner instead.";

/// One page tool as a composition root registers it.
pub struct ToolDefinition {
    pub id: &'static str,
    pub title: &'static str,
    /// Hand-written prose: what the tool is for. The result's fields are
    /// rendered from [`Self::output_schema`] after it.
    pub description: &'static str,
    pub input_schema: Value,
    pub output_type: &'static str,
    /// The result type's schema: draft 2020-12, subschemas inlined, each
    /// field carrying its doc comment as its description.
    pub output_schema: Value,
}

/// `wiki_list`'s result.
#[derive(Debug, Serialize, JsonSchema)]
pub struct WikiPages {
    /// The wiki's directory, outside the repository.
    pub store: PathBuf,
    /// Every page by name, each with its frontmatter `title` (null when it
    /// has none) and its `id` (a `urn:uuid:` IRI comments point at; null
    /// until the page has one).
    pub pages: Vec<WikiPageEntry>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct WikiPageEntry {
    pub name: String,
    pub title: Option<String>,
    pub id: Option<String>,
}

/// `wiki_read`'s result.
#[derive(Debug, Serialize, JsonSchema)]
pub struct WikiPageText {
    /// The page name read, or `concepts` for the concept file.
    pub page: String,
    /// The whole file, frontmatter included, never truncated: `wiki_edit`
    /// needs the exact text.
    pub text: String,
}

/// `wiki_write`'s result.
#[derive(Debug, Serialize, JsonSchema)]
pub struct WikiPageWritten {
    /// The page name written.
    pub page: String,
    /// The page's `id`, kept from the existing page or newly made.
    pub id: String,
}

/// `wiki_edit`'s result.
#[derive(Debug, Serialize, JsonSchema)]
pub struct WikiPageEdited {
    /// The page name edited.
    pub page: String,
    /// How many edits were applied; all of them, or the call fails.
    pub edited: usize,
}

/// A result type's schema as the catalog's legend reads it.
fn output_schema<T: JsonSchema>() -> Value {
    let settings = schemars::generate::SchemaSettings::draft2020_12().with(|settings| {
        settings.inline_subschemas = true;
    });
    settings
        .into_generator()
        .into_root_schema_for::<T>()
        .to_value()
}

/// The page tools.
pub fn tool_definitions() -> Vec<ToolDefinition> {
    let tool = |id, title, description, input_schema, output_type, output_schema| ToolDefinition {
        id,
        title,
        description,
        input_schema,
        output_type,
        output_schema,
    };
    vec![
        tool(
            "wiki_list",
            "List wiki pages",
            "List the project wiki's pages.",
            json!({"type": "object", "properties": {}, "additionalProperties": false}),
            "WikiPages",
            output_schema::<WikiPages>(),
        ),
        tool(
            "wiki_read",
            "Read a wiki page",
            "Read one project wiki page, or `concepts` for the concept \
             file.",
            json!({
                "type": "object",
                "properties": {"page": {"type": "string", "description": "Page name, e.g. `index`"}},
                "required": ["page"],
                "additionalProperties": false
            }),
            "WikiPageText",
            output_schema::<WikiPageText>(),
        ),
        tool(
            "wiki_write",
            "Write a wiki page",
            "Write a project wiki page whole, creating it if it does not exist. The text opens \
             with a `---` frontmatter block; leave out `id` and the page keeps its own. Use \
             `wiki_edit` to change part of an existing page.",
            json!({
                "type": "object",
                "properties": {
                    "page": {"type": "string", "description": "Page name: lowercase letters, digits, hyphens"},
                    "text": {"type": "string"}
                },
                "required": ["page", "text"],
                "additionalProperties": false
            }),
            "WikiPageWritten",
            output_schema::<WikiPageWritten>(),
        ),
        tool(
            "wiki_edit",
            "Edit a wiki page",
            "Replace exact strings in a project wiki page. Each `old` must occur exactly once in \
             the page as it stands after the edits before it; all edits apply or none do.",
            json!({
                "type": "object",
                "properties": {
                    "page": {"type": "string"},
                    "edits": {
                        "type": "array",
                        "minItems": 1,
                        "items": {
                            "type": "object",
                            "properties": {"old": {"type": "string"}, "new": {"type": "string"}},
                            "required": ["old", "new"],
                            "additionalProperties": false
                        }
                    }
                },
                "required": ["page", "edits"],
                "additionalProperties": false
            }),
            "WikiPageEdited",
            output_schema::<WikiPageEdited>(),
        ),
    ]
}

#[derive(Deserialize)]
struct PageInput {
    page: String,
}

#[derive(Deserialize)]
struct WriteInput {
    page: String,
    text: String,
}

#[derive(Deserialize)]
struct EditInput {
    page: String,
    edits: Vec<Edit>,
}

/// Runs page tool `tool_id` against `store`. `Err` is a message for the
/// model.
pub fn run_tool(store: &Store, tool_id: &str, input: &Value) -> Result<Value, String> {
    let parse = |error: serde_json::Error| format!("invalid input: {error}");
    let result = match tool_id {
        "wiki_list" => {
            let pages = store.list_pages().map_err(message)?;
            to_value(WikiPages {
                store: store.dir().to_path_buf(),
                pages: pages
                    .into_iter()
                    .map(|page| WikiPageEntry {
                        name: page.name,
                        title: page.title,
                        id: page.id.map(crate::page::urn),
                    })
                    .collect(),
            })
        }
        "wiki_read" => {
            let PageInput { page } = PageInput::deserialize(input).map_err(parse)?;
            let text = if page == "concepts" {
                std::fs::read_to_string(store.concepts_path()).map_err(|error| error.to_string())?
            } else {
                store.read_page(&page).map_err(message)?
            };
            to_value(WikiPageText { page, text })
        }
        "wiki_write" => {
            let WriteInput { page, text } = WriteInput::deserialize(input).map_err(parse)?;
            let id = store.write_page(&page, &text).map_err(message)?;
            to_value(WikiPageWritten {
                page,
                id: crate::page::urn(id),
            })
        }
        "wiki_edit" => {
            let EditInput { page, edits } = EditInput::deserialize(input).map_err(parse)?;
            store.edit_page(&page, &edits).map_err(message)?;
            to_value(WikiPageEdited {
                page,
                edited: edits.len(),
            })
        }
        other => return Err(format!("`{other}` is not a wiki tool")),
    };
    Ok(result)
}

fn to_value(result: impl Serialize) -> Value {
    serde_json::to_value(result).expect("tool results serialize")
}

fn message(error: WikiError) -> String {
    error.to_string()
}

/// The annotations in `thread` the owner made that no session has replied
/// to yet, in thread order.
pub fn unanswered(thread: &Thread) -> Vec<&Annotation> {
    let replies: Vec<&Annotation> = thread
        .annotations()
        .filter(|annotation| annotation.creator.kind == AgentType::Software)
        .collect();
    thread
        .annotations()
        .filter(|annotation| annotation.creator.kind == AgentType::Person)
        .filter(|asked| {
            !replies.iter().any(
                |reply| matches!(&reply.target, Target::Annotation(parent) if *parent == asked.id),
            )
        })
        .collect()
}

/// What a thread's session is told it does, at the start of its first
/// prompt ([`first_prompt`]): the thread role's text and the
/// `project-wiki` skill, whose page format it follows.
pub fn thread_instructions() -> String {
    let skill = crate::skill::SKILL_SOURCE;
    // The skill's front matter is for a skill registry, not for the model.
    let body = (skill.strip_prefix("---"))
        .and_then(|rest| rest.split_once("\n---"))
        .map_or(skill, |(_, body)| body);
    format!(
        "{THREAD_ROLE_PROMPT}\n\nThe `project-wiki` skill:\n\n{}",
        body.trim()
    )
}

/// The line that ends the prompt for comment `id`: what tells the prompt
/// apart in the session's history.
fn comment_marker(id: &str) -> String {
    format!("(wiki comment {id})")
}

/// The prompt that hands `annotation` in `thread` on page `page` (its
/// name) to the thread's session.
pub fn comment_prompt(
    store: &Store,
    page: &str,
    thread: &Thread,
    annotation: &Annotation,
) -> String {
    format!(
        "{}\n\n{}",
        thread_input(store, page, thread, annotation),
        comment_marker(&annotation.id)
    )
}

/// The prompt that starts a thread's session: [`thread_instructions`], then
/// the prompt for its first comment ([`comment_prompt`]), which still ends
/// it with the comment's marker. A resumed session is already told the role
/// in its history, so it is given only [`comment_prompt`].
pub fn first_prompt(store: &Store, page: &str, thread: &Thread, annotation: &Annotation) -> String {
    format!(
        "{}\n\n{}",
        thread_instructions(),
        comment_prompt(store, page, thread, annotation)
    )
}

/// What a thread's session has said of comment `id`, read from what the
/// agent sent for it (ACP `session/update`s as JSON, in order).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Answered {
    /// The comment's prompt is in the session.
    pub asked: bool,
    /// The turn that answers it has ended: its last agent message, empty
    /// when it gave none.
    pub answer: Option<String>,
}

/// [`Answered`] of comment `id`, from `messages`: the turn after the last
/// user message that carries the comment's marker.
pub fn answered(messages: &[Value], id: &str) -> Answered {
    let marker = comment_marker(id);
    let updates: Vec<&Value> = (messages.iter())
        .filter(|message| message["method"] == "session/update")
        .map(|message| &message["params"]["update"])
        .collect();
    let mut users = Vec::new();
    read_messages(&mut users, &updates, "user");
    let Some(asked_at) = users
        .iter()
        .rev()
        .find(|message| message.text.contains(&marker))
        .map(|message| message.at)
    else {
        return Answered::default();
    };
    let turn = &updates[asked_at..];
    let ended = turn.iter().position(|update| is_idle(update));
    let mut answers = Vec::new();
    read_messages(&mut answers, &turn[..ended.unwrap_or(turn.len())], "agent");
    Answered {
        asked: true,
        answer: ended.map(|_| {
            answers
                .last()
                .map(|message| message.text.clone())
                .unwrap_or_default()
        }),
    }
}

/// One of a session's messages, as its updates build it.
struct Message {
    /// The message's id in the session.
    id: String,
    /// The message's text so far.
    text: String,
    /// The index of the update that first carried the message.
    at: usize,
}

/// Folds into `messages` the `role` ("user" or "agent") messages among
/// `updates`: a chunk appends to the message of its id, and a whole message
/// replaces that message's text. A message joins `messages` where it first
/// appears.
fn read_messages(messages: &mut Vec<Message>, updates: &[&Value], role: &str) {
    for (at, update) in updates.iter().enumerate() {
        let Some(part) = update["sessionUpdate"]
            .as_str()
            .and_then(|kind| kind.strip_prefix(role))
        else {
            continue;
        };
        let text = match part {
            "_message_chunk" => chunk_text(&update["content"]),
            "_message" => blocks_text(&update["content"]),
            _ => continue,
        };
        let id = update["messageId"].as_str().unwrap_or_default();
        let append = part == "_message_chunk";
        match messages.iter_mut().find(|message| message.id == id) {
            Some(message) if append => message.text.push_str(&text),
            Some(message) => message.text = text,
            None => messages.push(Message {
                id: id.to_string(),
                text,
                at,
            }),
        }
    }
}

/// Whether `update` ends the session's turn.
fn is_idle(update: &Value) -> bool {
    update["sessionUpdate"] == "state_update" && update["state"] == "idle"
}

/// A content block's text; nothing for one that is not text.
fn chunk_text(block: &Value) -> String {
    match block["type"].as_str() {
        Some("text") => block["text"].as_str().unwrap_or_default().to_string(),
        _ => String::new(),
    }
}

fn blocks_text(blocks: &Value) -> String {
    (blocks.as_array().into_iter().flatten())
        .map(chunk_text)
        .collect()
}

/// The session input text for `annotation` in `thread` on page `page`
/// (its name). The thread's first message carries the quoted passage.
pub fn thread_input(store: &Store, page: &str, thread: &Thread, annotation: &Annotation) -> String {
    let question = &annotation.body.value;
    if annotation.id != thread.root.id {
        return format!("Follow-up in the thread on wiki page `{page}`:\n\n{question}");
    }
    let quote = annotation.quote();
    let passage = quote.as_ref().map_or(String::new(), |quote| {
        format!(
            "\nThe comment is on this passage (characters {}..{} of the page's text):\n\n> {}\n",
            quote.start,
            quote.end,
            quote.exact.replace('\n', "\n> ")
        )
    });
    let moved = quote
        .as_ref()
        .map_or("", |quote| passage_note(store, page, quote));
    format!("The owner commented on wiki page `{page}`.\n{passage}{moved}\n{question}")
}

/// What to tell the session about where the quoted passage is in the page as
/// it reads now: nothing while it is there as quoted, else that the page has
/// changed.
fn passage_note(store: &Store, page: &str, quote: &Quote) -> &'static str {
    let current = store
        .read_page(page)
        .ok()
        .map(|text| LogicalText::of_markdown(body(&text)))
        .map(|logical| anchor(&logical, quote));
    match current {
        Some(Anchor::Orphaned) => {
            "\nThe page has changed since, and the passage is no longer in it.\n"
        }
        Some(Anchor::Moved { exact: false, .. }) => {
            "\nThe page has changed since; the passage reads differently now.\n"
        }
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::annotation::{Agent, markdown_body};

    fn update(update: Value) -> Value {
        json!({"method": "session/update", "params": {"update": update}})
    }

    fn said(kind: &str, id: &str, text: &str) -> Value {
        update(
            json!({"sessionUpdate": kind, "messageId": id, "content": {"type": "text", "text": text}}),
        )
    }

    fn idle() -> Value {
        update(json!({"sessionUpdate": "state_update", "state": "idle"}))
    }

    /// A comment's answer is the last agent message of the turn after its
    /// prompt; a turn before it, or one still going, is not it.
    #[test]
    fn a_comments_answer_is_read_from_the_turn_after_its_prompt() {
        let mut messages = vec![
            said("user_message_chunk", "u0", "Earlier.\n\n(wiki comment c0)"),
            said("agent_message_chunk", "a0", "An earlier answer."),
            idle(),
        ];
        assert_eq!(answered(&messages, "c1"), Answered::default());
        messages.push(said("user_message_chunk", "u1", "Is this right?\n\n"));
        messages.push(said("user_message_chunk", "u1", "(wiki comment c1)"));
        assert_eq!(
            answered(&messages, "c1"),
            Answered {
                asked: true,
                answer: None
            }
        );
        messages.push(said("agent_message_chunk", "a1", "Let me look."));
        messages.push(said("agent_message_chunk", "a2", "Yes, "));
        messages.push(said("agent_message_chunk", "a2", "it is."));
        messages.push(update(json!({
            "sessionUpdate": "agent_message", "messageId": "a2",
            "content": [{"type": "text", "text": "Yes, it is right."}],
        })));
        messages.push(idle());
        assert_eq!(
            answered(&messages, "c1"),
            Answered {
                asked: true,
                answer: Some("Yes, it is right.".into())
            }
        );
        assert_eq!(
            answered(&messages, "c0").answer.as_deref(),
            Some("An earlier answer.")
        );
    }

    /// A thread's session is told the role and the skill, without the
    /// skill's front matter.
    #[test]
    fn a_threads_instructions_carry_the_role_and_the_skill() {
        let given = thread_instructions();
        assert!(given.starts_with(THREAD_ROLE_PROMPT), "{given}");
        assert!(given.contains("The `project-wiki` skill:"), "{given}");
        assert!(!given.contains("\nname: project-wiki"), "{given}");
    }

    /// The first prompt of a thread's session opens with the role and the
    /// skill, then the comment's prompt, whose marker still ends it.
    #[test]
    fn a_threads_first_prompt_opens_with_the_role_and_ends_with_the_comment_marker() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path());
        store
            .write_page("p", "---\ntitle: P\n---\nThe helper runs nono first.\n")
            .unwrap();
        let owner = Agent::person(Uuid::new_v4(), "owner");
        let (page, question) = store
            .ask("p", 4..10, owner, markdown_body("Which helper?"))
            .unwrap();
        let thread = &store.threads(page).unwrap()[0];
        let prompt = first_prompt(&store, "p", thread, &question);
        assert!(prompt.starts_with(THREAD_ROLE_PROMPT), "{prompt}");
        assert!(prompt.contains("The `project-wiki` skill:"), "{prompt}");
        assert!(prompt.contains("Which helper?"), "{prompt}");
        assert!(prompt.ends_with(&comment_marker(&question.id)), "{prompt}");
        let heard = update(json!({
            "sessionUpdate": "user_message",
            "messageId": "u0",
            "content": [{"type": "text", "text": prompt}],
        }));
        assert_eq!(
            answered(&[heard], &question.id),
            Answered {
                asked: true,
                answer: None
            }
        );
    }

    #[test]
    fn derived_ids_are_stable_and_distinct() {
        assert_eq!(derived_id("a"), derived_id("a"));
        assert_ne!(derived_id("a"), derived_id("b"));
        let session = Uuid::new_v4();
        assert_ne!(reply_id(session, "1"), reply_id(session, "2"));
    }

    #[test]
    fn a_question_stays_unanswered_until_a_session_replies_to_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path());
        store
            .write_page("p", "---\ntitle: P\n---\nThe helper runs nono first.\n")
            .unwrap();
        let owner = Agent::person(Uuid::new_v4(), "owner");
        let session = Agent::session(Uuid::new_v4());
        let (page, question) = store
            .ask("p", 4..10, owner.clone(), markdown_body("Which helper?"))
            .unwrap();
        let follow_up = store
            .reply(page, &question.id, owner, markdown_body("And why?"))
            .unwrap();
        let thread = &store.threads(page).unwrap()[0];
        assert_eq!(unanswered(thread), vec![&question, &follow_up]);
        store
            .reply(
                page,
                &question.id,
                session,
                markdown_body("The sandbox one."),
            )
            .unwrap();
        let thread = &store.threads(page).unwrap()[0];
        assert_eq!(unanswered(thread), vec![&follow_up]);

        let first = thread_input(&store, "p", thread, &question);
        assert!(first.contains("> helper"), "{first}");
        assert!(first.ends_with("Which helper?"), "{first}");
        let later = thread_input(&store, "p", thread, &follow_up);
        assert!(later.starts_with("Follow-up"), "{later}");
    }

    /// Every field the model reads about is documented, so the catalog's
    /// legend gives each one its meaning.
    #[test]
    fn every_tool_result_field_is_documented() {
        for definition in tool_definitions() {
            let properties = definition.output_schema["properties"]
                .as_object()
                .unwrap_or_else(|| panic!("{} has no top-level fields", definition.id));
            assert!(!properties.is_empty(), "{}", definition.id);
            for (name, property) in properties {
                assert!(
                    property.get("description").is_some(),
                    "{}: `{name}` has no doc comment",
                    definition.id
                );
            }
        }
    }

    #[test]
    fn the_tools_read_write_and_edit_pages() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path());
        run_tool(
            &store,
            "wiki_write",
            &json!({"page": "p", "text": "---\ntitle: P\n---\nold text\n"}),
        )
        .unwrap();
        run_tool(
            &store,
            "wiki_edit",
            &json!({"page": "p", "edits": [{"old": "old", "new": "new"}]}),
        )
        .unwrap();
        let read = run_tool(&store, "wiki_read", &json!({"page": "p"})).unwrap();
        assert!(read["text"].as_str().unwrap().ends_with("new text\n"));
        let list = run_tool(&store, "wiki_list", &json!({})).unwrap();
        assert_eq!(list["pages"][0]["name"], "p");
        assert!(run_tool(&store, "wiki_read", &json!({"page": "../x"})).is_err());
        assert!(
            run_tool(
                &store,
                "wiki_edit",
                &json!({"page": "p", "edits": [{"old": "zz", "new": ""}]})
            )
            .is_err()
        );
    }
}

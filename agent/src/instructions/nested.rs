//! The instructions of the levels below where the session works
//! (docs/agent-oikit-runtime-design.md, "リポジトリの指示文"): when a tool
//! reads, writes or edits a file, the `AGENTS.md` of each level from the
//! file's up to its repository's top level that the system prompt does not
//! hold, as a message the model sees and the person does not, before the
//! model is asked again. A file is given again when the conversation the
//! model sees no longer has it as it is now (it was compacted away, or it
//! changed).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use async_trait::async_trait;
use oi_kit_agent::operation::{Emitter, Operation, OperationResult, applied, not_applicable};
use oi_kit_provider_types::conversation::Conversation;
use oi_kit_provider_types::conversation::message::Message;
use serde_json::{Map, Value};

use super::{File, budget, project_file, put_together};
use crate::context::{ObservedModel, Window};
use crate::prompting::Prompting;
use crate::reports::calls_unanswered;
use crate::tools::{HasPlace, Reached};

/// The operation's name, under which each message is noted.
const NAME: &str = "nested_instructions";
/// The note a message carries: each file it gives, by its path, with the
/// fingerprint of what it said.
const NOTE: &str = "files";
/// The tag the message is wrapped in.
pub(crate) const TAG: &str = "instructions";

/// The operation, reading files as `prompting` says, for a window of
/// `window` tokens.
pub(crate) struct Nested {
    prompting: Arc<Prompting>,
    window: Arc<Window>,
}

impl Nested {
    pub(crate) fn new(prompting: Arc<Prompting>, window: Arc<Window>) -> Self {
        Self { prompting, window }
    }
}

#[async_trait]
impl<S, E> Operation<S, E> for Nested
where
    S: HasPlace + ObservedModel + Send + Sync + 'static,
    E: From<Message> + Send + 'static,
{
    fn name(&self) -> &'static str {
        NAME
    }

    async fn run(
        &self,
        session: &S,
        conversation: &Conversation,
        _emit: &Emitter,
    ) -> Result<OperationResult<E>> {
        if calls_unanswered(conversation) {
            return not_applicable();
        }
        let reached = session.data().get_or_default::<Reached>().take();
        if reached.is_empty() {
            return not_applicable();
        }
        let files = unseen(
            conversation,
            files(&self.prompting, session.place().root(), &reached),
        );
        if files.is_empty() {
            return not_applicable();
        }
        let window = self
            .window
            .tokens_for_session(session.observed_model())
            .await;
        applied([E::from(message(&files, budget(window)))])
    }
}

/// Those of `files` the conversation the model sees does not have as they
/// are now.
fn unseen(conversation: &Conversation, files: Vec<File>) -> Vec<File> {
    let given = given(conversation);
    (files.into_iter())
        .filter(|file| given.get(&key(file)) != Some(&fingerprint(&file.text)))
        .collect()
}

/// The message giving `files`, within `budget` characters, noted with what
/// it gives.
fn message(files: &[File], budget: usize) -> Message {
    let mut message = Message::user()
        .with_text(text(files, budget))
        .with_visibility(false, true);
    let note: Map<String, Value> = (files.iter())
        .map(|file| (key(file), Value::from(fingerprint(&file.text))))
        .collect();
    (message.metadata).set_operation_note(NAME, NOTE, Value::Object(note));
    message.with_generated_id_if_missing()
}

/// The files of the levels the files `reached` are at, up to each one's
/// repository's top level, that a session working in `root` does not hold
/// in its system prompt: those above first.
fn files(prompting: &Prompting, root: &Path, reached: &[PathBuf]) -> Vec<File> {
    let held: BTreeSet<PathBuf> = prompting.levels(root).into_iter().collect();
    // Each level, with the top level it is named from.
    let mut found: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
    for path in reached {
        let levels = (path.parent()).map_or_else(Vec::new, |dir| prompting.levels(dir));
        let Some(top) = levels.last().cloned() else {
            continue;
        };
        for level in levels.into_iter().filter(|level| !held.contains(level)) {
            found.entry(level).or_insert_with(|| top.clone());
        }
    }
    let mut levels: Vec<(PathBuf, PathBuf)> = found.into_iter().collect();
    levels.sort_by_key(|(level, _)| level.components().count());
    (levels.into_iter())
        .filter_map(|(level, top)| project_file(&level, &top))
        .collect()
}

/// What the conversation the model sees gives of each file: its fingerprint,
/// by its path, as the latest message that gave it says.
fn given(conversation: &Conversation) -> BTreeMap<String, String> {
    (conversation.messages().iter())
        .filter(|message| message.metadata.agent_visible)
        .filter_map(|message| message.metadata.operation_note(NAME, NOTE))
        .filter_map(Value::as_object)
        .flatten()
        .filter_map(|(path, print)| Some((path.clone(), print.as_str()?.to_string())))
        .collect()
}

/// The message giving `files`, within `budget` characters.
fn text(files: &[File], budget: usize) -> String {
    let intro = format!(
        "<{TAG}>\nHorizon wrote this, not the person, because a tool reached these \
         directories. Their AGENTS.md files ask this of your work there; a file nearer what \
         you reached refines those above it, and all of them refine the instructions you \
         were given before."
    );
    format!("{}\n</{TAG}>", put_together(intro, files, budget))
}

/// The note's name for `file`.
fn key(file: &File) -> String {
    file.path.display().to_string()
}

/// A fingerprint of `text`, the same in every process (64-bit FNV-1a).
fn fingerprint(text: &str) -> String {
    let hash = (text.bytes()).fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    format!("{hash:016x}")
}

#[cfg(test)]
mod tests;

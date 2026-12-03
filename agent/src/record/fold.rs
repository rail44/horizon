//! The one reading of a record (docs/agent-oikit-runtime-design.md,
//! "読み方"): the branch from the leaf back to the root, folded into the
//! conversation oi-kit's loop is given, the system prompt's sections, and
//! the last usage. Every reader of a session's conversation goes through
//! here.

use std::collections::HashMap;

use oi_kit_provider_types::conversation::Conversation;
use oi_kit_provider_types::conversation::message::{Message, MessageContent};
use oi_kit_provider_types::conversation::token_usage::ProviderUsage;

use super::{Entry, Line, MessageEdit, Section};
use crate::context::{cleared_copy, message_chars};

/// A session's branch, folded.
#[derive(Clone, Debug)]
pub(crate) struct Folded {
    pub(crate) conversation: Conversation,
    /// The system prompt's sections, in order.
    pub(crate) sections: Vec<(String, String)>,
    /// What the last request used; `None` once the conversation was
    /// replaced after it.
    pub(crate) usage: Option<ProviderUsage>,
    /// The characters clearing took out of what the model is sent since
    /// that request.
    pub(crate) cleared_chars: usize,
    /// The model the session switched to last: provider and model.
    pub(crate) model: Option<(String, String)>,
    /// The effort the session switched to last.
    pub(crate) effort: Option<String>,
    /// The mechanism options set last, by id.
    pub(crate) options: std::collections::BTreeMap<String, serde_json::Value>,
    /// The title given last.
    pub(crate) title: Option<String>,
    /// The background jobs started and not ended, by id: their command and
    /// the file their output goes to.
    pub(crate) jobs: std::collections::BTreeMap<String, (String, String)>,
    /// The children `task` started and not ended, by id: what each is for.
    pub(crate) tasks: std::collections::BTreeMap<String, String>,
}

/// Folds the branch that ends at the last of `lines`.
pub(crate) fn fold(lines: &[Line]) -> Folded {
    let branch = branch(lines);
    let mut messages: Vec<Message> = Vec::new();
    let mut sections: Vec<(String, String)> = Vec::new();
    let mut usage = None;
    let mut cleared_chars = 0;
    let mut model = None;
    let mut effort = None;
    let mut options = std::collections::BTreeMap::new();
    let mut title = None;
    let mut jobs = std::collections::BTreeMap::new();
    let mut tasks = std::collections::BTreeMap::new();
    for line in &branch {
        match &line.entry {
            Entry::Message { message } => messages.push(message.clone()),
            Entry::MessageEdit {
                target_id,
                edit: MessageEdit::Cleared { placeholders },
            } => {
                let target = (messages.iter())
                    .rposition(|message| message.id.as_deref() == Some(target_id.as_str()));
                if let Some(at) = target.filter(|at| messages[*at].is_agent_visible()) {
                    let copy = cleared_copy(&messages[at], placeholders);
                    cleared_chars +=
                        message_chars(&messages[at]).saturating_sub(message_chars(&copy));
                    messages[at].metadata.agent_visible = false;
                    messages.insert(at + 1, copy);
                }
            }
            Entry::MessageEdit { target_id, edit } => {
                if let Some(message) = (messages.iter_mut())
                    .rev()
                    .find(|message| message.id.as_deref() == Some(target_id.as_str()))
                {
                    apply(message, edit);
                }
            }
            Entry::Replace { conversation } => {
                messages = conversation.clone();
                usage = None;
                cleared_chars = 0;
            }
            Entry::Prompt { sections: patch } => apply_sections(&mut sections, patch),
            Entry::ModelChange {
                provider,
                model: id,
            } => model = Some((provider.clone(), id.clone())),
            Entry::ThinkingLevelChange { level } => effort = Some(level.clone()),
            Entry::OptionChange { config_id, value } => {
                options.insert(config_id.clone(), value.clone());
            }
            Entry::Title { title: given, .. } => title = Some(given.clone()),
            Entry::JobStarted { job, command, log } => {
                jobs.insert(job.clone(), (command.clone(), log.clone()));
            }
            Entry::JobEnded { job } => {
                jobs.remove(job);
            }
            Entry::TaskStarted { task, description } => {
                tasks.insert(task.clone(), description.clone());
            }
            Entry::TaskEnded { task } => {
                tasks.remove(task);
            }
            // Kept for what was decided, not for the conversation.
            Entry::JudgeVerdict { .. } | Entry::ContinuationVerdict { .. } => {}
            Entry::Usage { usage: used } => {
                usage = Some((**used).clone());
                cleared_chars = 0;
            }
        }
    }
    Folded {
        conversation: Conversation::new_unvalidated(messages),
        sections,
        usage,
        cleared_chars,
        model,
        effort,
        options,
        title,
        jobs,
        tasks,
    }
}

/// The entries from the root to the last line, following `parentId`.
fn branch(lines: &[Line]) -> Vec<&Line> {
    let by_id: HashMap<&str, &Line> = lines.iter().map(|line| (line.id.as_str(), line)).collect();
    let mut branch = Vec::new();
    let mut next = lines.last();
    while let Some(line) = next {
        branch.push(line);
        next = (line.parent_id.as_deref()).and_then(|parent| by_id.get(parent).copied());
    }
    branch.reverse();
    branch
}

fn apply(message: &mut Message, edit: &MessageEdit) {
    match edit {
        MessageEdit::Visibility {
            user_visible,
            agent_visible,
        } => {
            message.metadata.user_visible = *user_visible;
            message.metadata.agent_visible = *agent_visible;
        }
        MessageEdit::Note {
            operation,
            key,
            value,
        } => (message.metadata).set_operation_note(operation, key, value.clone()),
        MessageEdit::ToolMeta {
            tool_call_id,
            patch,
        } => {
            for content in &mut message.content {
                if let MessageContent::ToolRequest(request) = content
                    && request.id == *tool_call_id
                {
                    merge(
                        request
                            .tool_meta
                            .get_or_insert_with(|| serde_json::json!({})),
                        patch,
                    );
                }
            }
        }
        // Folded where the message is put in its place.
        MessageEdit::Cleared { .. } => {}
    }
}

/// Merges `patch`'s keys into `target` when both are objects; otherwise
/// `patch` replaces it.
fn merge(target: &mut serde_json::Value, patch: &serde_json::Value) {
    match (target.as_object_mut(), patch.as_object()) {
        (Some(target), Some(patch)) => {
            for (key, value) in patch {
                target.insert(key.clone(), value.clone());
            }
        }
        _ => *target = patch.clone(),
    }
}

fn apply_sections(sections: &mut Vec<(String, String)>, patch: &[Section]) {
    for section in patch {
        let at = sections.iter().position(|(name, _)| *name == section.name);
        match (&section.text, at) {
            (Some(text), Some(at)) => sections[at].1 = text.clone(),
            (Some(text), None) => sections.push((section.name.clone(), text.clone())),
            (None, Some(at)) => {
                sections.remove(at);
            }
            (None, None) => {}
        }
    }
}

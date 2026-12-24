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
    /// The names of the sections the session started with: those of its
    /// first `prompt` entry.
    pub(crate) started_with: std::collections::BTreeSet<String>,
    /// What the last request used; `None` once the conversation was
    /// replaced after it.
    pub(crate) usage: Option<ProviderUsage>,
    /// Whether `usage` came after the model was last switched. A usage
    /// from before a `model_change` names the model the session left.
    pub(crate) usage_current: bool,
    /// The characters clearing took out of what the model is sent since
    /// that request.
    pub(crate) cleared_chars: usize,
    /// The model the session switched to last: provider and model.
    pub(crate) model: Option<(String, String)>,
    /// The effort the session switched to last.
    pub(crate) effort: Option<String>,
    /// The mechanism options set last, by id.
    pub(crate) options: std::collections::BTreeMap<String, serde_json::Value>,
    /// What the parts kept of themselves, in order: each part's name and
    /// what it kept.
    pub(crate) states: Vec<(String, serde_json::Value)>,
}

impl Folded {
    /// What `part` kept of itself, in order.
    pub(crate) fn states<'a>(
        &'a self,
        part: &'a str,
    ) -> impl Iterator<Item = &'a serde_json::Value> + 'a {
        (self.states.iter())
            .filter(move |(of, _)| of == part)
            .map(|(_, value)| value)
    }

    /// The model the last request named, when that request came after the
    /// model was last switched.
    pub(crate) fn observed_model(&self) -> Option<&str> {
        self.usage
            .as_ref()
            .filter(|_| self.usage_current)
            .map(|usage| usage.model.as_str())
    }
}

/// Folds the branch that ends at the last of `lines`.
pub(crate) fn fold(lines: &[Line]) -> Folded {
    let branch = branch(lines);
    let mut messages: Vec<Message> = Vec::new();
    let mut sections: Vec<(String, String)> = Vec::new();
    let mut started_with = None;
    let mut usage = None;
    let mut usage_current = true;
    let mut cleared_chars = 0;
    let mut model = None;
    let mut effort = None;
    let mut options = std::collections::BTreeMap::new();
    let mut states = Vec::new();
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
                usage_current = false;
                cleared_chars = 0;
            }
            Entry::Prompt { sections: patch } => {
                started_with.get_or_insert_with(|| {
                    (patch.iter().map(|section| section.name.clone())).collect()
                });
                apply_sections(&mut sections, patch);
            }
            Entry::ModelChange {
                provider,
                model: id,
            } => {
                model = Some((provider.clone(), id.clone()));
                usage_current = false;
            }
            Entry::ThinkingLevelChange { level } => effort = Some(level.clone()),
            Entry::OptionChange { config_id, value } => {
                options.insert(config_id.clone(), value.clone());
            }
            Entry::State { part, value } => states.push((part.clone(), value.clone())),
            Entry::Unknown => {}
            Entry::Usage { usage: used } => {
                usage = Some((**used).clone());
                usage_current = true;
                cleared_chars = 0;
            }
        }
    }
    Folded {
        conversation: Conversation::new_unvalidated(messages),
        sections,
        started_with: started_with.unwrap_or_default(),
        usage,
        usage_current,
        cleared_chars,
        model,
        effort,
        options,
        states,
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

pub(crate) fn apply_sections(sections: &mut Vec<(String, String)>, patch: &[Section]) {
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

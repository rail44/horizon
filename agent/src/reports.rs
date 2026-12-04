//! What tells the model of the background jobs that ended
//! (docs/agent-oikit-runtime-design.md, "バックグラウンドのジョブ"): each
//! job's report, as a message the model sees and the person does not,
//! before the model is asked again.

use anyhow::Result;
use async_trait::async_trait;
use oi_kit_agent::operation::{Emitter, Operation, OperationResult, applied, not_applicable};
use oi_kit_provider_types::conversation::Conversation;
use oi_kit_provider_types::conversation::message::{Message, MessageContent};
use rmcp::model::Role;
use serde_json::Value;

use crate::tools::HasPlace;

/// The operation's name, under which each report's message is noted.
const NAME: &str = "job_reports";
/// The note a report's message carries: the job's id.
const NOTE: &str = "job";

/// The operation.
pub(crate) struct JobReports;

/// Whether the conversation ends in calls not yet answered: no message
/// comes between a call and its result.
pub(crate) fn calls_unanswered(conversation: &Conversation) -> bool {
    conversation.messages().last().is_some_and(|message| {
        message.role == Role::Assistant
            && (message.content.iter())
                .any(|content| matches!(content, MessageContent::ToolRequest(_)))
    })
}

#[async_trait]
impl<S, E> Operation<S, E> for JobReports
where
    S: HasPlace + Send + Sync + 'static,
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
        let reports = session.working().jobs().take_reports();
        if reports.is_empty() {
            return not_applicable();
        }
        applied(reports.iter().map(|report| {
            let mut message = Message::user()
                .with_text(report.text())
                .with_visibility(false, true);
            (message.metadata).set_operation_note(NAME, NOTE, Value::from(report.id()));
            E::from(message.with_generated_id_if_missing())
        }))
    }
}

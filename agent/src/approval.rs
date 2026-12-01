//! The containment tiers (docs/agent-oikit-runtime-design.md, "ファイルの
//! ツール・bash・封じ込めの承認"): from what a call reaches alone, whether it
//! runs or a person is asked. Nothing here knows how a tool runs.

use async_trait::async_trait;
use oi_kit_agent::tool_approval::{ApprovalDecision, ToolApproval};
use oi_kit_provider_types::conversation::Conversation;
use oi_kit_provider_types::conversation::message::ToolRequest;
use serde_json::Value;

use crate::tools::{self, HasPlace, Reach};

/// The tiers as oi-kit's tool approval.
pub(crate) struct Tiers;

#[async_trait]
impl<S: HasPlace + Send + Sync + 'static> ToolApproval<S> for Tiers {
    async fn check(
        &self,
        session: &S,
        _conversation: &Conversation,
        requests: &[&ToolRequest],
    ) -> anyhow::Result<Vec<ApprovalDecision>> {
        Ok((requests.iter())
            .map(|request| match &request.tool_call {
                Ok(call) => {
                    let arguments = Value::Object(call.arguments.clone().unwrap_or_default());
                    match tools::reach(session.place(), &call.name, arguments) {
                        Some(reach) => verdict(&call.name, &reach),
                        // Not a built-in tool's, or not readable: what answers
                        // it is an error, which runs nothing.
                        None => ApprovalDecision::Allow,
                    }
                }
                Err(_) => ApprovalDecision::Allow,
            })
            .collect())
    }
}

/// Whether a call of `tool` that reaches `reach` runs or is put to a
/// person, with what they are asked.
pub(crate) fn verdict(tool: &str, reach: &Reach) -> ApprovalDecision {
    let ask = |prompt: String| ApprovalDecision::Ask {
        prompt: Some(prompt),
    };
    if let Some(path) = &reach.writes_git_metadata {
        return ask(format!(
            "`{tool}` requested to write `{path}`, which is inside the repository's Git \
             metadata directory. Allow this?"
        ));
    }
    if let Some(path) = &reach.reads_outside {
        return ask(format!(
            "`{tool}` requested to read `{path}`, which is outside the session's workspace \
             root. Allow this?"
        ));
    }
    if reach.runs_on_host {
        return ask(
            "`bash` requested to run this call once outside the sandbox, with the host \
             process's ordinary authority. Later calls run sandboxed again."
                .to_string(),
        );
    }
    if !reach.hosts.is_empty() {
        let hosts: Vec<String> = reach.hosts.iter().map(|host| format!("`{host}`")).collect();
        return ask(format!(
            "`bash` asks to reach {} for this one call, from inside the sandbox. Allow it?",
            hosts.join(", ")
        ));
    }
    ApprovalDecision::Allow
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asks(decision: ApprovalDecision) -> Option<String> {
        match decision {
            ApprovalDecision::Ask { prompt } => prompt,
            ApprovalDecision::Allow => None,
            ApprovalDecision::Deny { reason } => panic!("denied: {reason}"),
        }
    }

    #[test]
    fn what_stays_inside_runs_without_asking() {
        assert!(asks(verdict("fs_read", &Reach::default())).is_none());
        assert!(asks(verdict("bash", &Reach::default())).is_none());
    }

    #[test]
    fn reading_outside_writing_git_metadata_running_on_the_host_and_new_hosts_are_asked() {
        let outside = Reach {
            reads_outside: Some("/etc/hosts".into()),
            ..Reach::default()
        };
        assert!(
            asks(verdict("fs_read", &outside))
                .unwrap()
                .contains("/etc/hosts")
        );
        let git = Reach {
            writes_git_metadata: Some(".git/config".into()),
            ..Reach::default()
        };
        assert!(
            asks(verdict("fs_write", &git))
                .unwrap()
                .contains("Git metadata")
        );
        let host = Reach {
            runs_on_host: true,
            ..Reach::default()
        };
        assert!(
            asks(verdict("bash", &host))
                .unwrap()
                .contains("outside the sandbox")
        );
        let hosts = Reach {
            hosts: vec!["example.com".into()],
            ..Reach::default()
        };
        assert!(
            asks(verdict("bash", &hosts))
                .unwrap()
                .contains("`example.com`")
        );
    }
}

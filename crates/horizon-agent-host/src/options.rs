//! The ids this agent gives its session config options and their values,
//! and its permission options. A client reads the options by their
//! categories, groups and kinds; it needs none of these.

/// `configId` of the session config option that selects the provider and
/// model (`category: model`, `select`).
pub const MODEL_CONFIG_ID: &str = "model";

/// `configId` of the session config option that selects the reasoning
/// effort (`category: thought_level`, `select`): each entry's value id is
/// the level's word (`"none"`, `"minimal"`, ... `"max"`), and the entries
/// are the levels the session's current model takes.
pub const EFFORT_CONFIG_ID: &str = "effort";

/// `configId` of the session config option a client sets at
/// `session/new` to choose the session's built-in tools: [`TOOLS_ALL`] or
/// [`TOOLS_READ_ONLY`], those that change nothing. The tools the client
/// hands the session (its MCP servers') stay either way. It is chosen when
/// the session starts and not changed after.
pub const TOOLS_CONFIG_ID: &str = "tools";
/// [`TOOLS_CONFIG_ID`]'s value for every built-in tool.
pub const TOOLS_ALL: &str = "all";
/// [`TOOLS_CONFIG_ID`]'s value for the built-in tools that change nothing.
pub const TOOLS_READ_ONLY: &str = "read-only";

/// `_horizon/retire`: the client has started a newer build of this agent,
/// which takes the new sessions and the resumed ones. This process lets
/// each session rest once its turn is over and no pane shows it -- `shown`
/// names those a pane shows, which an ACP attachment does not tell -- and
/// ends once it hosts none (`session::retire`). Sent again as `shown`
/// changes; answered with `null` at once. The shell runtime's `agent.rs`
/// sends it.
#[derive(
    Clone, Debug, serde::Serialize, serde::Deserialize, agent_client_protocol::JsonRpcRequest,
)]
#[request(method = "_horizon/retire", response = serde_json::Value)]
pub struct RetireRequest {
    /// The session ids a pane shows.
    #[serde(default)]
    pub shown: Vec<String>,
}

/// `optionId` of the approving choice on every `session/request_permission`.
pub const PERMISSION_OPTION_APPROVE: &str = "approve";
/// `optionId` of the denying choice on every `session/request_permission`.
pub const PERMISSION_OPTION_DENY: &str = "deny";

/// The `model` option's value id: `provider/model`, split at the first `/`
/// (provider names carry no `/`; model ids may).
pub fn encode_model_option_id(provider: &str, model: &str) -> String {
    format!("{provider}/{model}")
}

/// Inverse of [`encode_model_option_id`].
pub fn decode_model_option_id(id: &str) -> Option<(&str, &str)> {
    id.split_once('/')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_option_id_round_trips_and_splits_at_the_first_slash() {
        let id = encode_model_option_id("openrouter", "anthropic/claude-x");
        assert_eq!(id, "openrouter/anthropic/claude-x");
        assert_eq!(
            decode_model_option_id(&id),
            Some(("openrouter", "anthropic/claude-x"))
        );
        assert_eq!(decode_model_option_id("no-slash"), None);
    }
}

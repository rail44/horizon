//! The decision model (`config.toml`'s `decision_model`): a model that
//! answers named questions about a JSON state with probabilities, reached
//! at its provider entry's `decision_url` (System One's wire, as Clef
//! serves it). The approval judge and the turn-continuation check ask it.

use std::collections::BTreeMap;
use std::time::Duration;

use horizon_config::RawConfig;
use oi_kit_providers::api_client::{ApiClient, AuthMethod};
use serde::{Deserialize, Serialize};

/// `POST {decision_url}`'s body.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Request {
    pub(crate) model: String,
    /// What the questions are asked about.
    pub(crate) state: serde_json::Value,
    pub(crate) questions: BTreeMap<String, Question>,
}

/// One named question, tagged by `type`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub(crate) enum Question {
    /// Pick one label of `criteria`, each with what it means.
    Choice {
        instructions: String,
        criteria: BTreeMap<String, Option<String>>,
    },
    /// A yes/no question, answered with the probability of true.
    Noul {
        instructions: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        criteria: Option<NoulCriteria>,
    },
}

/// What `false` and `true` mean for a `noul` question.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct NoulCriteria {
    #[serde(rename = "false", default, skip_serializing_if = "Option::is_none")]
    pub(crate) if_false: Option<String>,
    #[serde(rename = "true", default, skip_serializing_if = "Option::is_none")]
    pub(crate) if_true: Option<String>,
}

/// The response body.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Response {
    pub(crate) answers: BTreeMap<String, Answer>,
}

/// One answer, tagged by `type`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub(crate) enum Answer {
    Choice {
        choice: String,
        probabilities: BTreeMap<String, f64>,
    },
    /// `noul` is the probability of true.
    Noul { noul: f64 },
    #[serde(other)]
    Other,
}

/// A connection to the decision model.
pub(crate) struct Decisions {
    client: ApiClient,
    /// The last segment of `decision_url`, posted to under the rest.
    path: String,
    pub(crate) model: String,
}

impl Decisions {
    /// `config`'s decision model, its key read by `key`; `None` when none is
    /// configured, why not when it is configured and not reached.
    pub(crate) fn read(
        config: &RawConfig,
        key: impl Fn(&str) -> Option<String>,
        timeout: Duration,
    ) -> Option<Result<Self, String>> {
        config.decision_model.as_ref()?;
        Some(Self::reach(config, key, timeout))
    }

    /// One that reaches nothing, for tests that only need there to be one.
    #[cfg(test)]
    pub(crate) fn for_test() -> Self {
        let client = ApiClient::with_timeout_and_tls(
            "http://127.0.0.1:9".to_string(),
            AuthMethod::BearerToken("key".to_string()),
            Duration::from_secs(1),
            None,
        )
        .expect("a client");
        Self {
            client,
            path: "decide".to_string(),
            model: "decider".to_string(),
        }
    }

    fn reach(
        config: &RawConfig,
        key: impl Fn(&str) -> Option<String>,
        timeout: Duration,
    ) -> Result<Self, String> {
        let decision = config.resolved_decision_model()?;
        let variable = (decision.provider.api_key_env.clone())
            .unwrap_or_else(|| default_key_variable(&decision.provider.vendor).to_string());
        let secret = key(&variable)
            .filter(|key| !key.is_empty())
            .ok_or_else(|| format!("decision_model has no key: `{variable}` is not set"))?;
        let (base, path) = (decision.url.rsplit_once('/'))
            .ok_or_else(|| format!("decision_url `{}` is not a URL", decision.url))?;
        let client = ApiClient::with_timeout_and_tls(
            base.to_string(),
            AuthMethod::BearerToken(secret),
            timeout,
            None,
        )
        .map_err(|error| format!("decision_url `{}`: {error}", decision.url))?;
        Ok(Self {
            client,
            path: path.to_string(),
            model: decision.model,
        })
    }

    /// The model's answers to `request`; why there are none.
    pub(crate) async fn ask(&self, request: &Request) -> Result<Response, String> {
        let body = serde_json::to_value(request).map_err(|error| error.to_string())?;
        let response = (self.client.api_post(&self.path, &body).await)
            .map_err(|error| format!("decision request failed: {error}"))?;
        let payload = response.payload.unwrap_or_default();
        if !response.status.is_success() {
            let message = (payload.get("error").and_then(serde_json::Value::as_str))
                .map_or_else(|| payload.to_string(), str::to_string);
            let message: String = message.chars().take(2_000).collect();
            return Err(format!(
                "decision request failed with HTTP {}: {message}",
                response.status.as_u16()
            ));
        }
        serde_json::from_value(payload)
            .map_err(|error| format!("decision response did not parse: {error}"))
    }
}

fn default_key_variable(vendor: &str) -> &'static str {
    match vendor {
        "ollama" => "OLLAMA_API_KEY",
        _ => "OPENAI_API_KEY",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wire_reads_clefs_own_example() {
        let response: Response = serde_json::from_str(
            r#"{"model": "clef", "answers": {
                "team": {"type": "choice", "choice": "billing",
                         "probabilities": {"billing": 0.9888, "technical": 0.0044},
                         "confidence": 0.9667},
                "refund": {"type": "noul", "noul": 0.9916},
                "score": {"type": "score", "score": 3}
            }, "usage": {"input_tokens": 332, "output_tokens": 0}}"#,
        )
        .unwrap();
        assert_eq!(response.answers["refund"], Answer::Noul { noul: 0.9916 });
        assert!(
            matches!(&response.answers["team"], Answer::Choice { choice, .. } if choice == "billing")
        );
        assert_eq!(response.answers["score"], Answer::Other);
        let question = serde_json::to_value(Question::Noul {
            instructions: "i".into(),
            criteria: Some(NoulCriteria {
                if_false: Some("no".into()),
                if_true: Some("yes".into()),
            }),
        })
        .unwrap();
        assert_eq!(
            question,
            serde_json::json!({ "type": "noul", "instructions": "i",
                                "criteria": { "false": "no", "true": "yes" } })
        );
    }
}

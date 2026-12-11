//! The decision model (`config.toml`'s `decision_model`): a model that
//! answers named questions about a JSON state with probabilities, asked on
//! System One's wire by oi-kit's client of it, at the decision endpoint
//! the pair names (docs/provider-configuration.md, "Decision endpoints").
//! The approval judge and the turn-continuation check ask it.

use std::time::Duration;

use crate::config::Config;
use oi_kit_providers::api_client::{ApiClient, AuthMethod};
use oi_kit_providers::decision::DecisionProvider;
pub(crate) use oi_kit_providers::decision::{
    DecisionAnswer as Answer, DecisionQuestion as Question, DecisionRequest as Request,
    DecisionResponse as Response, NoulCriteria,
};
use oi_kit_providers::typesafe::TypeSafeProvider;

use crate::keys::Keys;
use crate::provider::setup::Setup;

/// A connection to the decision model.
pub(crate) struct Decisions {
    asked: TypeSafeProvider,
    pub(crate) model: String,
}

impl Decisions {
    /// `config`'s decision model at its endpoint of `setup`, the key read
    /// from `keys`; `None` when none is configured, why not when it is
    /// configured and not reached.
    pub(crate) fn read(
        config: &Config,
        setup: &Setup,
        keys: &dyn Keys,
        timeout: Duration,
    ) -> Option<Result<Self, String>> {
        config.decision_model.as_ref()?;
        Some(Self::reach(config, setup, keys, timeout))
    }

    /// One that reaches nothing, for tests that only need there to be one.
    #[cfg(test)]
    pub(crate) fn for_test() -> Self {
        Self::at(
            "http://127.0.0.1:9",
            "key",
            "decider",
            Duration::from_secs(1),
        )
        .expect("a client")
    }

    fn at(host: &str, key: &str, model: &str, timeout: Duration) -> Result<Self, String> {
        let client = ApiClient::with_timeout_and_tls(
            host.to_string(),
            AuthMethod::BearerToken(key.to_string()),
            timeout,
            None,
        )
        .map_err(|error| format!("decision endpoint `{host}`: {error}"))?;
        Ok(Self {
            asked: TypeSafeProvider::new(client),
            model: model.to_string(),
        })
    }

    fn reach(
        config: &Config,
        setup: &Setup,
        keys: &dyn Keys,
        timeout: Duration,
    ) -> Result<Self, String> {
        let pair = config.resolved_decision_model()?;
        let endpoint = setup.decisions.get(&pair.provider).ok_or_else(|| {
            format!(
                "decision_model: `{}` is not a decision endpoint: run `horizon-agent configure`",
                pair.provider
            )
        })?;
        let key = (keys.get(&pair.provider))
            .map_err(|why| format!("decision_model: its key was not read: {why}"))?
            .filter(|key| !key.is_empty())
            .ok_or_else(|| {
                format!(
                    "decision_model: `{}` has no key: run `horizon-agent configure`",
                    pair.provider
                )
            })?;
        Self::at(&endpoint.host, &key, &pair.model, timeout)
    }

    /// The model's answers to `request`; why there are none.
    pub(crate) async fn ask(&self, request: &Request) -> Result<Response, String> {
        (self.asked.create_decision(request).await)
            .map_err(|error| format!("decision request failed: {error}"))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::keys::Held;
    use crate::provider::setup::DecisionEndpoint;

    fn setup() -> Setup {
        Setup {
            keys: crate::keys::Kept::Keystore,
            enabled: Vec::new(),
            decisions: BTreeMap::from([(
                "decider".to_string(),
                DecisionEndpoint {
                    host: "http://127.0.0.1:9/decisions".to_string(),
                },
            )]),
        }
    }

    #[test]
    fn the_decision_model_is_asked_at_the_endpoint_its_pair_names() {
        let config =
            crate::config::parse("decision_model = { provider = \"decider\", model = \"clef\" }\n")
                .unwrap();
        let timeout = Duration::from_secs(1);
        let reached = Decisions::read(&config, &setup(), &Held::of(&[("decider", "key")]), timeout);
        assert_eq!(reached.unwrap().unwrap().model, "clef");
        let unkeyed = Decisions::read(&config, &setup(), &Held::default(), timeout);
        let why = unkeyed.unwrap().err().unwrap();
        assert_eq!(
            why,
            "decision_model: `decider` has no key: run `horizon-agent configure`"
        );
        let unnamed = Decisions::read(&config, &Setup::default(), &Held::default(), timeout);
        let why = unnamed.unwrap().err().unwrap();
        assert!(
            why.contains("`decider` is not a decision endpoint"),
            "{why}"
        );
        let unset = crate::config::parse("").unwrap();
        assert!(Decisions::read(&unset, &setup(), &Held::default(), timeout).is_none());
    }
}

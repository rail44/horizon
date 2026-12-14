//! The agents a session can be of
//! (`docs/agent-as-extension-design.md`, "Agents of other makers"):
//! Horizon's own, which the shell gives, and those this extension's
//! settings name, `[extension.agent.agents.<name>]`, each with a
//! `command`, its program and then its arguments, or with `registry`, the
//! id of the ACP registry's entry it is started as.

use horizon_ui::guest::bindings::horizon::ui::{agent_program, settings};
use serde::Deserialize;

/// An agent a session can be of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    /// What it is named by: `rad-agent` for Horizon's own.
    pub name: String,
    /// Its program, then its arguments; none for one of the registry.
    pub command: Vec<String>,
    /// The id of the ACP registry's entry it is started as.
    pub registry: Option<String>,
}

/// The extension's settings, as the configuration has them.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Settings {
    agents: Entries,
}

/// `agents`, each entry by its name, in the file's order.
#[derive(Default)]
struct Entries(Vec<(String, Entry)>);

impl<'de> Deserialize<'de> for Entries {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Named;
        impl<'de> serde::de::Visitor<'de> for Named {
            type Value = Entries;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a table of agents, each by its name")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Entries, A::Error> {
                let mut entries = Vec::new();
                // (An entry that is not a table of these is left out, as
                // one that names nothing to start is.)
                while let Some((name, entry)) = map.next_entry::<String, serde_json::Value>()? {
                    let entry = serde_json::from_value(entry).unwrap_or_default();
                    entries.push((name, entry));
                }
                Ok(Entries(entries))
            }
        }
        deserializer.deserialize_map(Named)
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Entry {
    command: Option<Vec<String>>,
    registry: Option<String>,
}

impl Entry {
    /// How it is started: by its command where that names a program,
    /// else as the registry's entry it names; `None` where neither.
    fn start(&self) -> Option<(Vec<String>, Option<String>)> {
        let named = |text: &&String| !text.trim().is_empty();
        let command = self.command.as_ref();
        if let Some(command) = command.filter(|command| command.first().is_some_and(|p| named(&p)))
        {
            return Some((command.clone(), None));
        }
        let id = self.registry.as_ref().filter(named)?;
        Some((Vec::new(), Some(id.trim().to_string())))
    }
}

/// The short name shown in pickers and session summaries.
pub fn display_name(name: &str) -> &str {
    match name {
        "rad-agent" => "rad",
        other => other,
    }
}

/// Older configurations and CLI invocations named the bundled agent `horizon`.
pub fn canonical_name(name: String) -> String {
    if name == "horizon" {
        default_agent()
    } else {
        name
    }
}

/// The agents `settings`, JSON, name, after `own`: Horizon's own first,
/// started as the shell gives it unless the settings name a command for
/// its name, then the settings' others in their order.
fn listed(own: Option<agent_program::Agent>, settings: &str) -> Vec<Agent> {
    let mut agents: Vec<Agent> = (own.into_iter())
        .map(|own| Agent {
            name: own.name,
            command: own.command,
            registry: None,
        })
        .collect();
    let settings: Settings = serde_json::from_str(settings).unwrap_or_default();
    for (name, entry) in settings.agents.0 {
        let Some((command, registry)) = entry.start() else {
            continue;
        };
        let agent = Agent {
            name: canonical_name(name),
            command,
            registry,
        };
        match agents.iter_mut().find(|known| known.name == agent.name) {
            Some(known) => *known = agent,
            None => agents.push(agent),
        }
    }
    agents
}

/// The agents a session can be of, the default first, as `settings`,
/// JSON, has them.
pub fn of(settings: &str) -> Vec<Agent> {
    listed(agent_program::own_agent(), settings)
}

/// The agents a session can be of, the default first, as the settings
/// are now.
pub fn agents() -> Vec<Agent> {
    // (The stream of what they come to be is let go of: each asking reads
    // them again.)
    let (now, _) = settings::settings();
    of(&now)
}

/// The default agent's name: Horizon's own.
pub fn default_agent() -> String {
    agent_program::own_agent().map_or_else(|| "rad-agent".to_string(), |own| own.name)
}

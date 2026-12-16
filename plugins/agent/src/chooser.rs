//! The agent a new session is of, asked of its person over the workspace
//! (`docs/agent-as-extension-design.md`, "Agents of other makers"): the
//! agents in their order, the default first, and under them the way to
//! the agents' settings, which picks none and shows them in a new tab.
//! Typing narrows the rows; Enter or a click picks one; Escape, or
//! anything else that takes the list away, picks none.

use horizon_components::PickerRow;

use crate::agents::Agent;

mod styles {
    horizon_ui::css_module! {"
        .agent-chooser { display: flex; flex-direction: column; width: 560px; max-height: 400px; }
    "}
}

fn holds(text: &str, query: &str) -> bool {
    let query = query.trim().to_ascii_lowercase();
    query.is_empty() || text.to_ascii_lowercase().contains(&query)
}

/// What a row picks.
#[derive(Clone)]
enum Picked {
    /// The agent of that name.
    Agent(String),
    /// The agents' settings, in place of a session.
    Settings,
}

/// What the row of the agents' settings is called.
const SETTINGS: &str = "Agent Settings…";

/// The rows for what is typed: each agent by its name, with its command,
/// and the agents' settings.
fn rows(agents: &[Agent], query: &str) -> Vec<PickerRow<Picked>> {
    let agents = (agents.iter())
        .filter(|agent| holds(&agent.name, query))
        .map(|agent| PickerRow {
            value: Picked::Agent(agent.name.clone()),
            name: crate::agents::display_name(&agent.name).to_string(),
            about: agent.command.join(" "),
            danger: false,
            disabled: false,
        });
    let settings = holds(SETTINGS, query).then(|| PickerRow {
        value: Picked::Settings,
        name: SETTINGS.to_string(),
        about: "Install, remove and update the agents a session can be of.".to_string(),
        danger: false,
        disabled: false,
    });
    agents.chain(settings).collect()
}

/// The name of the agent picked among `agents`; none when the list is
/// taken away without one, or the agents' settings are picked, which are
/// then shown in a new tab.
pub async fn ask(agents: Vec<Agent>) -> Option<String> {
    let picked = crate::modal::ask(
        styles::AGENT_CHOOSER,
        move |query: String| rows(&agents, &query),
        "pick",
        "agent",
        Some("No agent matches"),
    )
    .await;
    match picked? {
        Picked::Agent(name) => Some(name),
        Picked::Settings => {
            horizon_ui::guest::show_stateless("agents", horizon_ui::guest::Place::NewTab);
            None
        }
    }
}

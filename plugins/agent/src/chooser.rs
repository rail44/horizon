//! The agent a new session is of, asked of its person over the workspace
//! when there are several (`docs/agent-as-extension-design.md`, "Agents of
//! other makers"): the agents in their order, the default first. Typing
//! narrows the rows; Enter or a click picks one; Escape, or anything else
//! that takes the list away, picks none.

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

/// The rows for what is typed: each agent by its name, with its command.
fn rows(agents: &[Agent], query: &str) -> Vec<PickerRow<String>> {
    (agents.iter())
        .filter(|agent| holds(&agent.name, query))
        .map(|agent| PickerRow {
            value: agent.name.clone(),
            name: crate::agents::display_name(&agent.name).to_string(),
            about: agent.command.join(" "),
            danger: false,
            disabled: false,
        })
        .collect()
}

/// The name of the agent picked among `agents`; none when the list is
/// taken away without one.
pub async fn ask(agents: Vec<Agent>) -> Option<String> {
    crate::modal::ask(
        styles::AGENT_CHOOSER,
        move |query: String| rows(&agents, &query),
        "start",
        "agent",
        Some("No agent matches"),
    )
    .await
}

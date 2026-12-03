//! The agent a new session is of, asked of its person over the workspace
//! when there are several (`docs/agent-as-extension-design.md`, "Agents of
//! other makers"): the agents in their order, the default first. Typing
//! narrows the rows; Enter or a click picks one; Escape, or anything else
//! that takes the list away, picks none.

use std::cell::Cell;
use std::rc::Rc;

use horizon_components::{Picker, PickerRow};
use horizon_ui::guest::bindings::horizon::ui::agent_program::Agent;
use horizon_ui::{Callback, el, on_cleanup};

use crate::wait::Slot;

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
            name: agent.name.clone(),
            about: agent.command.join(" "),
            danger: false,
            disabled: false,
        })
        .collect()
}

/// The name of the agent picked among `agents`; none when the list is
/// taken away without one.
pub async fn ask(agents: Vec<Agent>) -> Option<String> {
    let picked = Slot::new();
    let waited = picked.clone();
    // The answer is the first given: a pick, or none as the list goes.
    let given = Rc::new(Cell::new(false));
    let answer = move |name: Option<String>| {
        if !given.replace(true) {
            picked.fill(name);
        }
    };
    horizon_ui::guest::modal(move |close| {
        let left = answer.clone();
        on_cleanup(move || left(None));
        let (choosing, leaving) = (close.clone(), close);
        let picker = Picker {
            rows: Callback::new(move |query: String| rows(&agents, &query)),
            on_pick: Callback::new(move |name: String| {
                answer(Some(name));
                choosing.close();
            }),
            enter: "start".to_string(),
            prompt: "agent".into(),
            nothing: Some("No agent matches".into()),
            escape: (
                "close".to_string(),
                Some(Callback::new(move |()| leaving.close())),
            ),
        };
        el("div").class(styles::AGENT_CHOOSER).child(picker)
    });
    waited.take().await
}

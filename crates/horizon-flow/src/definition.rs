//! A flow as it is written, and what is wrong with one that cannot be
//! carried out.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::flow::{ASKS, UNEXPECTED};

/// A flow as it is written.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Definition {
    /// What the flow does: what one is picked by.
    pub description: String,
    /// The step it begins at.
    pub start: String,
    /// The sessions that take part, by the names the steps know them by.
    pub sessions: BTreeMap<String, Session>,
    pub steps: BTreeMap<String, Step>,
}

/// A session that takes part in a flow.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Session {
    /// What it is there for: added to its instructions.
    pub role: String,
}

/// A step: a prompt asked of a session, and where the flow goes once the
/// turn it starts has ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    /// The session asked, by its name. Steps of one session share what it
    /// has seen.
    pub session: String,
    pub prompt: String,
    /// The step that follows whatever the turn came to. A step with
    /// neither this nor `on` ends the flow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    /// The ways the turn can end that the flow tells apart, by name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub on: BTreeMap<String, Outcome>,
    /// How many times the step may be run. The flow stops where it would
    /// be run once more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<u32>,
}

/// A way a step's turn can end.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Outcome {
    /// What tells that the turn ended this way.
    pub when: String,
    /// The step that follows. None: the flow ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

impl Step {
    /// The steps that can follow it.
    fn follow(&self) -> impl Iterator<Item = &str> {
        (self.next.iter())
            .chain(self.on.values().filter_map(|outcome| outcome.next.as_ref()))
            .map(String::as_str)
    }
}

impl Definition {
    /// The flow written as TOML in `text`, checked; or what is wrong with
    /// it.
    pub fn from_toml(text: &str) -> Result<Self, String> {
        let definition: Self = toml::from_str(text).map_err(|error| error.to_string())?;
        definition.check()?;
        Ok(definition)
    }

    /// The flow written as JSON in `text`, checked; or what is wrong with
    /// it.
    pub fn from_json(text: &str) -> Result<Self, String> {
        let definition: Self = serde_json::from_str(text).map_err(|error| error.to_string())?;
        definition.check()?;
        Ok(definition)
    }

    /// Everything that keeps the flow from being carried out, a line
    /// each.
    pub fn check(&self) -> Result<(), String> {
        let mut wrong = Vec::new();
        if !self.steps.contains_key(&self.start) {
            wrong.push(format!("`start` names `{}`, which is no step", self.start));
        }
        for (name, step) in &self.steps {
            if !self.sessions.contains_key(&step.session) {
                wrong.push(format!(
                    "the step `{name}` asks `{}`, which is no session",
                    step.session
                ));
            }
            if step.next.is_some() && !step.on.is_empty() {
                wrong.push(format!(
                    "the step `{name}` has both `next` and `on`: where it goes is said by one"
                ));
            }
            for reserved in [ASKS, UNEXPECTED] {
                if step.on.contains_key(reserved) {
                    wrong.push(format!(
                        "the step `{name}` has `on.{reserved}`, a name every step has of its own"
                    ));
                }
            }
            for next in step.follow() {
                if !self.steps.contains_key(next) {
                    wrong.push(format!(
                        "the step `{name}` goes on to `{next}`, which is no step"
                    ));
                }
            }
            if step.max == Some(0) {
                wrong.push(format!("the step `{name}` has `max = 0`: it could not run"));
            }
        }
        // (What follows reads the graph, which is whole only now.)
        if !wrong.is_empty() {
            return Err(wrong.join("\n"));
        }
        let reached = self.reached();
        for name in self.steps.keys() {
            if !reached.contains(name.as_str()) {
                wrong.push(format!("no step goes on to the step `{name}`"));
            }
        }
        if let Some(round) = self.unbounded() {
            wrong.push(format!(
                "the steps {} go round with no `max` on any of them",
                round
                    .iter()
                    .map(|name| format!("`{name}`"))
                    .collect::<Vec<_>>()
                    .join(" -> ")
            ));
        }
        match wrong.is_empty() {
            true => Ok(()),
            false => Err(wrong.join("\n")),
        }
    }

    /// The steps the flow can come to from its start.
    fn reached(&self) -> BTreeSet<&str> {
        let mut reached = BTreeSet::new();
        let mut ahead = vec![self.start.as_str()];
        while let Some(name) = ahead.pop() {
            if reached.insert(name) {
                ahead.extend(self.steps[name].follow());
            }
        }
        reached
    }

    /// Steps the flow could go round for ever: a round of them none of
    /// which has a `max`, from one of them back to it.
    fn unbounded(&self) -> Option<Vec<&str>> {
        // The steps without `max` alone: a round among them is one
        // nothing bounds.
        let free = |name: &str| self.steps[name].max.is_none();
        let mut done = BTreeSet::new();
        for start in self.steps.keys().map(String::as_str) {
            let mut path = Vec::new();
            if let Some(round) = self.round_from(start, &free, &mut path, &mut done) {
                return Some(round);
            }
        }
        None
    }

    fn round_from<'a>(
        &'a self,
        name: &'a str,
        free: &impl Fn(&str) -> bool,
        path: &mut Vec<&'a str>,
        done: &mut BTreeSet<&'a str>,
    ) -> Option<Vec<&'a str>> {
        if !free(name) {
            return None;
        }
        if let Some(at) = path.iter().position(|on| *on == name) {
            let mut round = path[at..].to_vec();
            round.push(name);
            return Some(round);
        }
        if done.contains(name) {
            return None;
        }
        path.push(name);
        for next in self.steps[name].follow() {
            if let Some(round) = self.round_from(next, free, path, done) {
                return Some(round);
            }
        }
        path.pop();
        done.insert(name);
        None
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The flow of `docs/task-workflow-design.md`.
    pub const REVIEWED: &str = r#"
        description = "Implement a change in a worktree, have it reviewed, and land it."
        start = "implement"

        [sessions.implementer]
        role = "Implements the change asked for."

        [sessions.reviewer]
        role = "Reviews the branch's diff. Changes no file."

        [steps.implement]
        session = "implementer"
        prompt = "Implement the change and commit it."
        next = "review"

        [steps.review]
        session = "reviewer"
        prompt = "Review the branch's diff."
        on.pass = { when = "Nothing is to be fixed.", next = "gate" }
        on.findings = { when = "Something is to be fixed.", next = "fix" }

        [steps.fix]
        session = "implementer"
        prompt = "Fix what the review found and commit."
        next = "review"
        max = 3

        [steps.gate]
        session = "implementer"
        prompt = "Run scripts/gate.sh and say how it went."
        on.ok = { when = "The gate passed.", next = "land" }
        on.failed = { when = "The gate failed.", next = "fix" }

        [steps.land]
        session = "implementer"
        prompt = "Land the branch on main."
    "#;

    fn refused(text: &str) -> String {
        Definition::from_toml(text).expect_err("the flow is refused")
    }

    /// A flow of one session, whose steps are `steps`.
    fn of(steps: &str) -> String {
        format!(
            "description = \"\"\nstart = \"a\"\n[sessions.s]\nrole = \"\"\n{steps}",
            steps = steps
        )
    }

    #[test]
    fn the_flow_of_the_design_is_read() {
        let flow = Definition::from_toml(REVIEWED).expect("the flow");
        assert_eq!(flow.start, "implement");
        assert_eq!(flow.steps["fix"].max, Some(3));
        assert_eq!(
            flow.steps["review"].on["pass"].next.as_deref(),
            Some("gate")
        );
        assert_eq!(flow.steps["land"].next, None);
    }

    #[test]
    fn a_flow_reads_the_same_from_json() {
        let flow = Definition::from_toml(REVIEWED).expect("the flow");
        let json = serde_json::to_string(&flow).expect("as JSON");
        assert_eq!(Definition::from_json(&json), Ok(flow));
    }

    #[test]
    fn a_start_that_is_no_step_is_refused() {
        let said = refused(&of("[steps.b]\nsession = \"s\"\nprompt = \"\""));
        assert!(said.contains("`start` names `a`"), "{said}");
    }

    #[test]
    fn a_step_that_goes_on_to_no_step_is_refused() {
        let said = refused(&of(
            "[steps.a]\nsession = \"s\"\nprompt = \"\"\nnext = \"b\"",
        ));
        assert!(said.contains("`a` goes on to `b`"), "{said}");
    }

    #[test]
    fn a_step_of_no_session_is_refused() {
        let said = refused(&of("[steps.a]\nsession = \"t\"\nprompt = \"\""));
        assert!(said.contains("`a` asks `t`"), "{said}");
    }

    #[test]
    fn a_step_nothing_goes_on_to_is_refused() {
        let said = refused(&of(
            "[steps.a]\nsession = \"s\"\nprompt = \"\"\n[steps.b]\nsession = \"s\"\nprompt = \"\"",
        ));
        assert!(said.contains("no step goes on to the step `b`"), "{said}");
    }

    #[test]
    fn steps_that_go_round_with_no_max_are_refused() {
        let said = refused(&of(
            "[steps.a]\nsession = \"s\"\nprompt = \"\"\nnext = \"b\"\n\
             [steps.b]\nsession = \"s\"\nprompt = \"\"\non.again = { when = \"\", next = \"a\" }\n\
             on.over = { when = \"\" }",
        ));
        assert!(said.contains("`a` -> `b` -> `a`"), "{said}");
    }

    #[test]
    fn steps_that_go_round_are_read_where_one_has_a_max() {
        let text = of(
            "[steps.a]\nsession = \"s\"\nprompt = \"\"\nnext = \"b\"\nmax = 2\n\
             [steps.b]\nsession = \"s\"\nprompt = \"\"\non.again = { when = \"\", next = \"a\" }\n\
             on.over = { when = \"\" }",
        );
        assert!(Definition::from_toml(&text).is_ok());
    }

    #[test]
    fn a_step_with_both_next_and_on_is_refused() {
        let said = refused(&of(
            "[steps.a]\nsession = \"s\"\nprompt = \"\"\nnext = \"a\"\nmax = 1\n\
             on.x = { when = \"\" }",
        ));
        assert!(said.contains("both `next` and `on`"), "{said}");
    }

    #[test]
    fn an_outcome_named_as_every_steps_own_is_refused() {
        let said = refused(&of(
            "[steps.a]\nsession = \"s\"\nprompt = \"\"\non.asks = { when = \"\" }",
        ));
        assert!(said.contains("`on.asks`"), "{said}");
    }

    #[test]
    fn everything_wrong_is_said_at_once() {
        let said = refused(&of(
            "[steps.a]\nsession = \"t\"\nprompt = \"\"\nnext = \"b\"\nmax = 0",
        ));
        assert_eq!(said.lines().count(), 3, "{said}");
    }
}

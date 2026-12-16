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

/// The sessions kept across flows that a flow's steps can ask, by their
/// names: declared apart from any flow.
pub type Declared = BTreeMap<String, Session>;

/// A session that takes part in a flow, or one declared to be kept across
/// flows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Session {
    /// What it is there for: what it is told before the first it is asked
    /// ([`Session::first`]).
    pub role: String,
    /// The agent and the options it is started with, by the name the
    /// routes of whoever carries the flow out give them. None: one is
    /// picked as the session is started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<String>,
}

impl Session {
    /// The first `prompt` the session is asked: its role comes before it,
    /// which the session has in its history from there.
    pub fn first(&self, prompt: &str) -> String {
        format!(
            "Your role in this session:\n\n{}\n\n{prompt}",
            self.role.trim()
        )
    }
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
    /// The step that follows whatever the turn came to, written as its
    /// name; or the steps that do, side by side, written as a list of
    /// theirs. A step with neither this nor `on` ends the flow.
    #[serde(default, with = "steps", skip_serializing_if = "Vec::is_empty")]
    pub next: Vec<String>,
    /// The ways the turn can end that the flow tells apart, by name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub on: BTreeMap<String, Outcome>,
    /// How many times the step may be run. The flow stops where it would
    /// be run once more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<u32>,
    /// Whether it waits for the steps started side by side with those it
    /// is come to from: it is run once each of them has come to it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub join: bool,
}

/// Steps written as one's name, or as a list of names.
mod steps {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Written {
        One(String),
        Many(Vec<String>),
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<String>, D::Error> {
        Ok(match Written::deserialize(from)? {
            Written::One(step) => vec![step],
            Written::Many(steps) => steps,
        })
    }

    pub fn serialize<S: Serializer>(steps: &Vec<String>, to: S) -> Result<S::Ok, S::Error> {
        match steps.as_slice() {
            [one] => to.serialize_str(one),
            many => many.serialize(to),
        }
    }
}

/// A way a step's turn can end.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Outcome {
    /// What tells that the turn ended this way.
    pub when: String,
    /// The step that follows, or the steps that do, side by side, as a
    /// step's own `next` says them. None: the flow ends.
    #[serde(default, with = "steps", skip_serializing_if = "Vec::is_empty")]
    pub next: Vec<String>,
}

impl Step {
    /// The steps that can follow it.
    fn follow(&self) -> impl Iterator<Item = &str> {
        self.ways().flatten().map(String::as_str)
    }

    /// Where it can go on to, each way its turn can end: the steps that
    /// follow, none where the flow ends.
    fn ways(&self) -> impl Iterator<Item = &Vec<String>> {
        let own = self.on.is_empty().then_some(&self.next);
        own.into_iter()
            .chain(self.on.values().map(|outcome| &outcome.next))
    }
}

/// The sessions kept across flows that `text` declares, as TOML: a table
/// each, by its name.
pub fn declared_from_toml(text: &str) -> Result<Declared, String> {
    toml::from_str(text).map_err(|error| error.to_string())
}

impl Definition {
    /// The flow written as TOML in `text`, checked where `declared` are
    /// the sessions kept across flows; or what is wrong with it.
    pub fn from_toml(text: &str, declared: &Declared) -> Result<Self, String> {
        let definition: Self = toml::from_str(text).map_err(|error| error.to_string())?;
        definition.check(declared)?;
        Ok(definition)
    }

    /// The flow written as JSON in `text`, checked as [`Self::from_toml`]
    /// checks; or what is wrong with it.
    pub fn from_json(text: &str, declared: &Declared) -> Result<Self, String> {
        let definition: Self = serde_json::from_str(text).map_err(|error| error.to_string())?;
        definition.check(declared)?;
        Ok(definition)
    }

    /// The sessions of `declared` its steps ask: those they name that
    /// are none of its own.
    pub fn kept(&self, declared: &Declared) -> Declared {
        (self.steps.values())
            .filter(|step| !self.sessions.contains_key(&step.session))
            .filter_map(|step| declared.get_key_value(&step.session))
            .map(|(name, session)| (name.clone(), session.clone()))
            .collect()
    }

    /// Everything that keeps the flow from being carried out, a line
    /// each. A session a step asks is one of the flow's own, else one of
    /// `declared`.
    pub fn check(&self, declared: &Declared) -> Result<(), String> {
        let mut wrong = Vec::new();
        if !self.steps.contains_key(&self.start) {
            wrong.push(format!("`start` names `{}`, which is no step", self.start));
        }
        for (name, step) in &self.steps {
            if !self.sessions.contains_key(&step.session) && !declared.contains_key(&step.session) {
                wrong.push(format!(
                    "the step `{name}` asks `{}`, which is no session of the flow's, and none \
                     kept across flows",
                    step.session
                ));
            }
            if !step.next.is_empty() && !step.on.is_empty() {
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
        self.check_side_by_side(&mut wrong);
        match wrong.is_empty() {
            true => Ok(()),
            false => Err(wrong.join("\n")),
        }
    }

    /// What is wrong with the steps started side by side, added to
    /// `wrong`. Those a step starts are each the first of a branch: the
    /// steps come to from it before a `join` step. The branches are to
    /// come to one `join` step, and to nothing else outside themselves;
    /// they share no step and no session, and start no steps side by
    /// side of their own.
    fn check_side_by_side(&self, wrong: &mut Vec<String>) {
        let mut joined = BTreeSet::new();
        for (from, step) in &self.steps {
            for started in step.ways().filter(|way| way.len() > 1) {
                joined.extend(self.check_branches(from, started, wrong));
            }
        }
        for (name, step) in &self.steps {
            if step.join && !joined.contains(name.as_str()) {
                wrong.push(format!(
                    "the step `{name}` has `join`, and no steps started side by side come to it"
                ));
            }
        }
    }

    /// Checks the branches `from` starts, whose first steps are
    /// `started`: the `join` steps they come to.
    fn check_branches<'a>(
        &'a self,
        from: &str,
        started: &'a [String],
        wrong: &mut Vec<String>,
    ) -> BTreeSet<&'a str> {
        let mut joins = BTreeSet::new();
        let mut branches: Vec<(&str, BTreeSet<&str>)> = Vec::new();
        for first in started {
            if self.steps[first].join {
                wrong.push(format!(
                    "the step `{from}` starts `{first}` beside other steps, and `{first}` is \
                     the `join` step that waits for them"
                ));
                continue;
            }
            let mut branch = BTreeSet::new();
            let mut ahead = vec![first.as_str()];
            while let Some(name) = ahead.pop() {
                let step = &self.steps[name];
                if step.join {
                    joins.insert(name);
                    continue;
                }
                if !branch.insert(name) {
                    continue;
                }
                if step.ways().any(Vec::is_empty) {
                    wrong.push(format!(
                        "the flow can end at the step `{name}`, come to from `{first}`, which \
                         `{from}` starts beside other steps: they are to come to a `join` step"
                    ));
                }
                if step.ways().any(|way| way.len() > 1) {
                    wrong.push(format!(
                        "the step `{name}` starts steps side by side, and is come to from \
                         `{first}`, which `{from}` starts beside other steps"
                    ));
                    continue;
                }
                ahead.extend(step.follow());
            }
            branches.push((first, branch));
        }
        match joins.len() {
            1 => {}
            0 => wrong.push(format!(
                "the steps `{from}` starts side by side come to no `join` step"
            )),
            _ => wrong.push(format!(
                "the steps `{from}` starts side by side come to more than one `join` step: {}",
                named(&joins)
            )),
        }
        for (at, (first, branch)) in branches.iter().enumerate() {
            for (other, beside) in &branches[..at] {
                let shared: BTreeSet<&str> = branch.intersection(beside).copied().collect();
                if !shared.is_empty() {
                    wrong.push(format!(
                        "`{from}` starts `{other}` and `{first}` side by side, and both come \
                         to {}",
                        named(&shared)
                    ));
                }
                let sessions = |branch: &BTreeSet<&'a str>| -> BTreeSet<&'a str> {
                    (branch.iter())
                        .map(|name| self.steps[*name].session.as_str())
                        .collect()
                };
                let (ours, theirs) = (sessions(branch), sessions(beside));
                let asked: BTreeSet<&str> = ours.intersection(&theirs).copied().collect();
                if !asked.is_empty() {
                    wrong.push(format!(
                        "`{from}` starts `{other}` and `{first}` side by side, and the steps \
                         after both ask the session {}: a session has one turn at a time",
                        named(&asked)
                    ));
                }
            }
        }
        joins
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

/// `names`, each as code, in a line.
fn named(names: &BTreeSet<&str>) -> String {
    let names: Vec<String> = names.iter().map(|name| format!("`{name}`")).collect();
    names.join(", ")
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
        Definition::from_toml(text, &Declared::new()).expect_err("the flow is refused")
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
        let flow = Definition::from_toml(REVIEWED, &Declared::new()).expect("the flow");
        assert_eq!(flow.start, "implement");
        assert_eq!(flow.steps["fix"].max, Some(3));
        assert_eq!(flow.steps["review"].on["pass"].next, ["gate"]);
        assert!(flow.steps["land"].next.is_empty());
    }

    #[test]
    fn a_session_names_its_route_or_leaves_it_to_be_picked() {
        let text = REVIEWED.replacen(
            "[sessions.reviewer]",
            "[sessions.reviewer]\nroute = \"hard\"",
            1,
        );
        let flow = Definition::from_toml(&text, &Declared::new()).expect("the flow");
        assert_eq!(flow.sessions["reviewer"].route.as_deref(), Some("hard"));
        assert_eq!(flow.sessions["implementer"].route, None);
    }

    #[test]
    fn a_step_asks_a_session_kept_across_flows() {
        let text = REVIEWED.replacen("session = \"reviewer\"", "session = \"owner\"", 1);
        let said = refused(&text);
        assert!(
            said.contains("`review` asks `owner`, which is no session"),
            "{said}"
        );
        let owner = Session {
            role: "Owns the domain.".to_string(),
            route: Some("hard".to_string()),
        };
        let declared = Declared::from([
            ("owner".to_string(), owner.clone()),
            ("implementer".to_string(), owner.clone()),
            ("other".to_string(), owner.clone()),
        ]);
        let flow = Definition::from_toml(&text, &declared).expect("the flow");
        // (One of the flow's own of a name is the flow's, and one no
        // step asks is not the flow's to keep.)
        assert_eq!(
            flow.kept(&declared),
            Declared::from([("owner".to_string(), owner)])
        );
    }

    #[test]
    fn a_flow_reads_the_same_from_json() {
        let flow = Definition::from_toml(REVIEWED, &Declared::new()).expect("the flow");
        let json = serde_json::to_string(&flow).expect("as JSON");
        assert_eq!(Definition::from_json(&json, &Declared::new()), Ok(flow));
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
        assert!(Definition::from_toml(&text, &Declared::new()).is_ok());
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

    /// A flow whose first step starts `front` and `back` side by side,
    /// which come to `merge`.
    pub const SIDE_BY_SIDE: &str = r#"
        description = "Change both sides and put them together."
        start = "plan"

        [sessions.lead]
        role = "Plans the change and puts it together."

        [sessions.front]
        role = "Changes the front."

        [sessions.back]
        role = "Changes the back."

        [steps.plan]
        session = "lead"
        prompt = "Plan the change."
        next = ["front", "back"]

        [steps.front]
        session = "front"
        prompt = "Change the front."
        next = "merge"

        [steps.back]
        session = "back"
        prompt = "Change the back."
        on.done = { when = "The back is changed.", next = "merge" }
        on.more = { when = "There is more to change.", next = "back" }
        max = 3

        [steps.merge]
        session = "lead"
        prompt = "Put the two together."
        join = true
    "#;

    /// A flow whose step `a` starts `b` and `c` side by side, with
    /// `rest` after them.
    fn beside(rest: &str) -> String {
        format!(
            "description = \"\"\nstart = \"a\"\n\
             [sessions.s]\nrole = \"\"\n[sessions.t]\nrole = \"\"\n[sessions.u]\nrole = \"\"\n\
             [steps.a]\nsession = \"s\"\nprompt = \"\"\nnext = [\"b\", \"c\"]\n{rest}"
        )
    }

    #[test]
    fn steps_started_side_by_side_that_come_to_a_join_are_read() {
        let flow = Definition::from_toml(SIDE_BY_SIDE, &Declared::new()).expect("the flow");
        assert_eq!(flow.steps["plan"].next, ["front", "back"]);
        assert!(flow.steps["merge"].join);
        let json = serde_json::to_string(&flow).expect("as JSON");
        assert!(json.contains(r#""next":["front","back"]"#), "{json}");
        assert!(json.contains(r#""next":"merge""#), "{json}");
        assert_eq!(Definition::from_json(&json, &Declared::new()), Ok(flow));
    }

    #[test]
    fn steps_an_outcome_starts_side_by_side_are_read() {
        let text = of("[sessions.t]\nrole = \"\"\n[sessions.u]\nrole = \"\"\n\
             [steps.a]\nsession = \"s\"\nprompt = \"\"\n\
             on.go = { when = \"\", next = [\"b\", \"c\"] }\non.no = { when = \"\" }\n\
             [steps.b]\nsession = \"t\"\nprompt = \"\"\nnext = \"d\"\n\
             [steps.c]\nsession = \"u\"\nprompt = \"\"\nnext = \"d\"\n\
             [steps.d]\nsession = \"s\"\nprompt = \"\"\njoin = true");
        assert_eq!(
            Definition::from_toml(&text, &Declared::new()).map(|_| ()),
            Ok(())
        );
    }

    #[test]
    fn steps_side_by_side_that_come_to_no_join_are_refused() {
        let said = refused(&beside(
            "[steps.b]\nsession = \"t\"\nprompt = \"\"\nnext = \"d\"\n\
             [steps.c]\nsession = \"u\"\nprompt = \"\"\nnext = \"d\"\n\
             [steps.d]\nsession = \"s\"\nprompt = \"\"",
        ));
        assert!(said.contains("come to no `join` step"), "{said}");
        // (And `d`, which both come to, is where the flow could end.)
        assert!(said.contains("both come to `d`"), "{said}");
    }

    #[test]
    fn a_branch_the_flow_can_end_in_is_refused() {
        let said = refused(&beside(
            "[steps.b]\nsession = \"t\"\nprompt = \"\"\nnext = \"d\"\n\
             [steps.c]\nsession = \"u\"\nprompt = \"\"\n\
             on.ok = { when = \"\", next = \"d\" }\non.no = { when = \"\" }\n\
             [steps.d]\nsession = \"s\"\nprompt = \"\"\njoin = true",
        ));
        assert!(said.contains("the flow can end at the step `c`"), "{said}");
    }

    #[test]
    fn branches_that_ask_one_session_are_refused() {
        let said = refused(&beside(
            "[steps.b]\nsession = \"t\"\nprompt = \"\"\nnext = \"d\"\n\
             [steps.c]\nsession = \"t\"\nprompt = \"\"\nnext = \"d\"\n\
             [steps.d]\nsession = \"s\"\nprompt = \"\"\njoin = true",
        ));
        assert!(said.contains("ask the session `t`"), "{said}");
    }

    #[test]
    fn a_branch_that_starts_steps_side_by_side_is_refused() {
        let said = refused(&beside(
            "[steps.b]\nsession = \"t\"\nprompt = \"\"\nnext = \"d\"\n\
             [steps.c]\nsession = \"u\"\nprompt = \"\"\nnext = \"a\"\nmax = 2\n\
             [steps.d]\nsession = \"s\"\nprompt = \"\"\njoin = true",
        ));
        assert!(
            said.contains("the step `a` starts steps side by side, and is come to from `c`"),
            "{said}"
        );
    }

    #[test]
    fn branches_that_come_to_two_joins_are_refused() {
        let said = refused(&beside(
            "[steps.b]\nsession = \"t\"\nprompt = \"\"\nnext = \"d\"\n\
             [steps.c]\nsession = \"u\"\nprompt = \"\"\nnext = \"e\"\n\
             [steps.d]\nsession = \"s\"\nprompt = \"\"\njoin = true\nnext = \"e\"\n\
             [steps.e]\nsession = \"s\"\nprompt = \"\"\njoin = true",
        ));
        assert!(
            said.contains("more than one `join` step: `d`, `e`"),
            "{said}"
        );
    }

    #[test]
    fn a_join_nothing_side_by_side_comes_to_is_refused() {
        let said = refused(&of(
            "[steps.a]\nsession = \"s\"\nprompt = \"\"\njoin = true",
        ));
        assert!(said.contains("`a` has `join`"), "{said}");
    }
}

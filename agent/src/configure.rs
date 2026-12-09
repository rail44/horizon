//! `horizon-agent configure`: asks a person which providers the agent's models
//! are of and for their keys, in the terminal it is run in
//! (docs/provider-configuration.md). It turns a built-in provider on or
//! off, writes the file of an endpoint that is not built in, names a
//! decision endpoint, and stores each one's key in the keystore. An ACP
//! client that runs an agent's login in a terminal is told of it as the
//! agent's one authentication method.

use crate::keys::Keys;
use crate::provider::known::{self, Definition, Key};
use crate::provider::setup::{DecisionEndpoint, Home};
use crate::tools::web::search::EXA_KEY;

/// The argument that runs it.
pub const COMMAND: &str = "configure";

/// The id of the ACP authentication method that is it.
pub(crate) const METHOD: &str = "horizon-configure";

/// The person in the terminal.
pub trait Ask {
    /// Which of `choices` they take, by its place; `None` when they leave.
    fn pick(&mut self, prompt: &str, choices: &[String]) -> Result<Option<usize>, String>;
    /// A line they type, which may be empty.
    fn text(&mut self, prompt: &str) -> Result<String, String>;
    /// A line they type that is not shown, which may be empty.
    fn secret(&mut self, prompt: &str) -> Result<String, String>;
    fn say(&mut self, line: &str);
}

/// The terminal the process is in.
pub struct Terminal;

impl Ask for Terminal {
    fn pick(&mut self, prompt: &str, choices: &[String]) -> Result<Option<usize>, String> {
        dialoguer::FuzzySelect::new()
            .with_prompt(prompt)
            .items(choices)
            .default(0)
            .max_length(12)
            .interact_opt()
            .map_err(|error| error.to_string())
    }

    fn text(&mut self, prompt: &str) -> Result<String, String> {
        dialoguer::Input::<String>::new()
            .with_prompt(prompt)
            .allow_empty(true)
            .interact_text()
            .map(|line| line.trim().to_string())
            .map_err(|error| error.to_string())
    }

    fn secret(&mut self, prompt: &str) -> Result<String, String> {
        dialoguer::Password::new()
            .with_prompt(prompt)
            .allow_empty_password(true)
            .interact()
            .map(|line| line.trim().to_string())
            .map_err(|error| error.to_string())
    }

    fn say(&mut self, line: &str) {
        println!("{line}");
    }
}

/// How much of what a provider says of itself a line of the list shows,
/// in characters.
const ABOUT: usize = 56;

/// What a line of the list stands for.
enum Line {
    /// A provider: one of `providers/`, or a built-in one.
    Provider {
        known: Definition,
        file: bool,
        on: bool,
    },
    Decision(String),
    Exa,
    AddEndpoint,
    AddDecision,
    Done,
}

/// Asks until the person is done; why it stopped before that.
pub fn run(home: &Home, keys: &dyn Keys, ask: &mut dyn Ask) -> Result<(), String> {
    loop {
        let lines = lines(home, keys)?;
        let shown: Vec<String> = lines.iter().map(|(shown, _)| shown.clone()).collect();
        let Some(picked) = ask.pick("Set up", &shown)? else {
            return Ok(());
        };
        let done = match &lines[picked].1 {
            Line::Done => return Ok(()),
            Line::Provider { known, file, on } => provider(home, keys, ask, known, *file, *on),
            Line::Decision(name) => decision(home, keys, ask, name),
            Line::Exa => exa(keys, ask),
            Line::AddEndpoint => add_endpoint(home, keys, ask),
            Line::AddDecision => add_decision(home, keys, ask),
        };
        // What was asked and not done is told, and the list is shown again.
        if let Err(why) = done {
            ask.say(&why);
        }
    }
}

/// The list: what is set up first, then what adds something, then the
/// built-in providers that are off.
fn lines(home: &Home, keys: &dyn Keys) -> Result<Vec<(String, Line)>, String> {
    let setup = home.setup()?;
    let files = known::custom(home.custom()?);
    let stored = |name: &str| matches!(keys.get(name), Ok(Some(key)) if !key.is_empty());
    let mut lines = Vec::new();
    let of_provider = |known: &Definition, on: bool| {
        let unkeyed = on && known.key == Key::Needed && !stored(&known.name);
        let mark = match (on, unkeyed) {
            (true, true) => "! ",
            (true, false) => "✓ ",
            (false, _) => "  ",
        };
        // (A line of the list is one line of the terminal.)
        let about = known.about.as_deref().map(|about| {
            let cut: String = about.chars().take(ABOUT).collect();
            let more = if cut.len() < about.len() { "…" } else { "" };
            format!(" — {cut}{more}")
        });
        let key = if unkeyed { " (no key stored)" } else { "" };
        format!(
            "{mark}{} [{}]{}{key}",
            known.display,
            known.name,
            about.unwrap_or_default()
        )
    };
    for known in &files {
        let line = Line::Provider {
            known: known.clone(),
            file: true,
            on: true,
        };
        lines.push((of_provider(known, true), line));
    }
    let built_in: Vec<Definition> = (known::built_in().into_iter())
        .filter(|known| !files.iter().any(|file| file.name == known.name))
        .collect();
    let is_on = |known: &Definition| setup.enabled.contains(&known.name);
    for known in built_in.iter().filter(|known| is_on(known)) {
        let line = Line::Provider {
            known: known.clone(),
            file: false,
            on: true,
        };
        lines.push((of_provider(known, true), line));
    }
    for (name, endpoint) in &setup.decisions {
        let mark = if stored(name) { "✓ " } else { "! " };
        let shown = format!("{mark}Decision endpoint [{name}] — {}", endpoint.host);
        lines.push((shown, Line::Decision(name.clone())));
    }
    let mark = if stored(EXA_KEY) { "✓ " } else { "  " };
    lines.push((format!("{mark}Exa [{EXA_KEY}] — web search"), Line::Exa));
    lines.push((
        "+ Add an endpoint that speaks OpenAI's chat-completions wire…".to_string(),
        Line::AddEndpoint,
    ));
    lines.push((
        "+ Add a decision endpoint (System One)…".to_string(),
        Line::AddDecision,
    ));
    for known in built_in.iter().filter(|known| !is_on(known)) {
        let line = Line::Provider {
            known: known.clone(),
            file: false,
            on: false,
        };
        lines.push((of_provider(known, false), line));
    }
    lines.push(("Done".to_string(), Line::Done));
    Ok(lines)
}

/// What a person does to something that is set up.
enum Change {
    Key,
    Remove,
}

fn change(ask: &mut dyn Ask, what: &str, key: bool) -> Result<Option<Change>, String> {
    let mut choices = Vec::new();
    if key {
        choices.push(("Store a new key".to_string(), Some(Change::Key)));
    }
    choices.push(("Remove it".to_string(), Some(Change::Remove)));
    choices.push(("Back".to_string(), None));
    let shown: Vec<String> = choices.iter().map(|(shown, _)| shown.clone()).collect();
    let picked = ask.pick(what, &shown)?;
    Ok(picked.and_then(|picked| choices.swap_remove(picked).1))
}

/// Asks for the key of `name` and stores it; whether one is stored after.
/// An empty answer keeps what is stored.
fn ask_key(keys: &dyn Keys, ask: &mut dyn Ask, name: &str, shown: &str) -> Result<bool, String> {
    let stored = keys.get(name)?.is_some_and(|key| !key.is_empty());
    let keeps = match stored {
        true => " (Enter keeps the one that is stored)",
        false => "",
    };
    let key = ask.secret(&format!("Key of {shown}{keeps}"))?;
    if key.is_empty() {
        return Ok(stored);
    }
    keys.set(name, &key)?;
    Ok(true)
}

/// Forgets the key of `name`, unless something else set up is named so.
fn forget_key(home: &Home, keys: &dyn Keys, name: &str) -> Result<(), String> {
    let setup = home.setup()?;
    let named = setup.enabled.iter().any(|on| on == name)
        || setup.decisions.contains_key(name)
        || home.custom()?.iter().any(|file| file.name == name);
    match named {
        true => Ok(()),
        false => keys.remove(name),
    }
}

fn provider(
    home: &Home,
    keys: &dyn Keys,
    ask: &mut dyn Ask,
    known: &Definition,
    file: bool,
    on: bool,
) -> Result<(), String> {
    let takes_key = known.key != Key::None;
    if on {
        match change(ask, &known.display, takes_key)? {
            Some(Change::Key) => {
                ask_key(keys, ask, &known.name, &known.display)?;
            }
            Some(Change::Remove) => {
                if file {
                    home.remove_custom(&known.name)?;
                } else {
                    let mut setup = home.setup()?;
                    setup.enabled.retain(|name| name != &known.name);
                    home.save(&setup)?;
                }
                forget_key(home, keys, &known.name)?;
                ask.say(&format!("{} is removed.", known.display));
            }
            None => {}
        }
        return Ok(());
    }
    let keyed = match takes_key {
        true => ask_key(keys, ask, &known.name, &known.display)?,
        false => false,
    };
    if known.key == Key::Needed && !keyed {
        return Err(format!(
            "{} is not turned on: it has no key.",
            known.display
        ));
    }
    let mut setup = home.setup()?;
    setup.enabled.push(known.name.clone());
    home.save(&setup)?;
    ask.say(&format!(
        "{} is turned on: name it as `{}` in config.toml's model pairs.",
        known.display, known.name
    ));
    Ok(())
}

fn decision(home: &Home, keys: &dyn Keys, ask: &mut dyn Ask, name: &str) -> Result<(), String> {
    match change(ask, &format!("Decision endpoint {name}"), true)? {
        Some(Change::Key) => {
            ask_key(keys, ask, name, name)?;
        }
        Some(Change::Remove) => {
            let mut setup = home.setup()?;
            setup.decisions.remove(name);
            home.save(&setup)?;
            forget_key(home, keys, name)?;
            ask.say(&format!("The decision endpoint {name} is removed."));
        }
        None => {}
    }
    Ok(())
}

fn exa(keys: &dyn Keys, ask: &mut dyn Ask) -> Result<(), String> {
    let stored = keys.get(EXA_KEY)?.is_some_and(|key| !key.is_empty());
    if stored && matches!(change(ask, "Exa", true)?, Some(Change::Remove)) {
        keys.remove(EXA_KEY)?;
        ask.say("Exa's key is removed: web_search goes through Exa's public search.");
        return Ok(());
    }
    ask_key(keys, ask, EXA_KEY, "Exa")?;
    Ok(())
}

/// A name a provider or a decision endpoint can have: what a file and a
/// model pair can be named by, and not what something else's key is
/// stored under.
fn name(ask: &mut dyn Ask) -> Result<String, String> {
    let name = ask.text("Name (as config.toml's model pairs will name it)")?;
    let spelled = !name.is_empty()
        && (name.chars()).all(|char| char.is_ascii_alphanumeric() || "-_.".contains(char))
        && !name.starts_with('.');
    if !spelled {
        return Err(format!(
            "`{name}` is not a name: letters, digits, `-`, `_` and `.` make one."
        ));
    }
    if name == EXA_KEY {
        return Err(format!("`{name}` is the name Exa's key is stored under."));
    }
    Ok(name)
}

/// An `http` or `https` URL a person types, without a trailing `/`.
fn url(ask: &mut dyn Ask, prompt: &str) -> Result<String, String> {
    let typed = ask.text(prompt)?;
    let parsed = reqwest::Url::parse(&typed).map_err(|error| format!("`{typed}`: {error}"))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(format!("`{typed}` is not an http or https URL."));
    }
    Ok(typed.trim_end_matches('/').to_string())
}

fn add_endpoint(home: &Home, keys: &dyn Keys, ask: &mut dyn Ask) -> Result<(), String> {
    let name = name(ask)?;
    if home.custom()?.iter().any(|file| file.name == name) {
        return Err(format!("There is a provider named `{name}` already."));
    }
    let base_url = url(
        ask,
        "Base URL (what an OpenAI client is given, e.g. https://host/v1)",
    )?;
    let mut config = known::endpoint(&name, &base_url);
    let key = ask.secret("Key (Enter if it takes none, or keeps the one stored under the name)")?;
    if !key.is_empty() {
        keys.set(&name, &key)?;
    }
    config.requires_auth = keys.get(&name)?.is_some_and(|key| !key.is_empty());
    home.save_custom(&config)?;
    ask.say(&format!(
        "{name} is added: name it as `{name}` in config.toml's model pairs."
    ));
    Ok(())
}

fn add_decision(home: &Home, keys: &dyn Keys, ask: &mut dyn Ask) -> Result<(), String> {
    let name = name(ask)?;
    let mut setup = home.setup()?;
    if setup.decisions.contains_key(&name) {
        return Err(format!(
            "There is a decision endpoint named `{name}` already."
        ));
    }
    let host = url(
        ask,
        "Host (v1/systemone is asked under it, e.g. https://api.liquid.ai/decisions)",
    )?;
    if !ask_key(keys, ask, &name, &name)? {
        return Err(format!(
            "The decision endpoint {name} is not added: it has no key."
        ));
    }
    setup
        .decisions
        .insert(name.clone(), DecisionEndpoint { host });
    home.save(&setup)?;
    ask.say(&format!(
        "{name} is added: name it as `{name}` in config.toml's decision_model."
    ));
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::*;
    use crate::keys::Held;

    /// A person who answers what a test wrote for them: a pick by a part
    /// of the line it takes, a line by itself.
    struct Scripted {
        answers: VecDeque<&'static str>,
        said: Vec<String>,
    }

    impl Scripted {
        fn of(answers: &[&'static str]) -> Self {
            Self {
                answers: answers.iter().copied().collect(),
                said: Vec::new(),
            }
        }

        fn next(&mut self, prompt: &str) -> &'static str {
            (self.answers.pop_front()).unwrap_or_else(|| panic!("nothing answers `{prompt}`"))
        }
    }

    impl Ask for Scripted {
        fn pick(&mut self, prompt: &str, choices: &[String]) -> Result<Option<usize>, String> {
            let part = self.next(prompt);
            let place = choices.iter().position(|choice| choice.contains(part));
            Ok(Some(
                place.unwrap_or_else(|| panic!("no `{part}` in {choices:?}")),
            ))
        }

        fn text(&mut self, prompt: &str) -> Result<String, String> {
            Ok(self.next(prompt).to_string())
        }

        fn secret(&mut self, prompt: &str) -> Result<String, String> {
            Ok(self.next(prompt).to_string())
        }

        fn say(&mut self, line: &str) {
            self.said.push(line.to_string());
        }
    }

    fn home(about: &str) -> (std::path::PathBuf, Home) {
        let dir = std::env::temp_dir().join(format!(
            "horizon-agent-configure-{about}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        (dir.clone(), Home::at(dir))
    }

    #[test]
    fn a_built_in_provider_is_turned_on_with_its_key_and_off_without_it() {
        let (dir, home) = home("built-in");
        let keys = Held::default();
        let mut person = Scripted::of(&["[deepseek]", "secret", "Done"]);
        run(&home, &keys, &mut person).unwrap();
        assert_eq!(home.setup().unwrap().enabled, ["deepseek"]);
        assert_eq!(keys.get("deepseek"), Ok(Some("secret".to_string())));
        assert!(person.said[0].contains("`deepseek`"), "{:?}", person.said);

        // It is listed as set up, and removed with its key.
        let mut person = Scripted::of(&["✓ DeepSeek", "Remove it", "Done"]);
        run(&home, &keys, &mut person).unwrap();
        assert!(home.setup().unwrap().enabled.is_empty());
        assert_eq!(keys.get("deepseek"), Ok(None));

        // Without a key it stays off, and the person is told.
        let mut person = Scripted::of(&["[deepseek]", "", "Done"]);
        run(&home, &keys, &mut person).unwrap();
        assert!(home.setup().unwrap().enabled.is_empty());
        assert!(person.said[0].contains("has no key"), "{:?}", person.said);

        // One that takes no key is turned on unasked.
        let mut person = Scripted::of(&["[ollama]", "Done"]);
        run(&home, &keys, &mut person).unwrap();
        assert_eq!(home.setup().unwrap().enabled, ["ollama"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_endpoint_and_a_decision_endpoint_of_one_name_share_its_key() {
        let (dir, home) = home("endpoints");
        let keys = Held::default();
        let mut person = Scripted::of(&[
            "Add an endpoint",
            "deepinfra",
            "https://api.deepinfra.com/v1/openai/",
            "secret",
            "Add a decision endpoint",
            "deepinfra",
            "https://api.deepinfra.com",
            "",
            "Done",
        ]);
        run(&home, &keys, &mut person).unwrap();
        let files = home.custom().unwrap();
        assert_eq!(files[0].name, "deepinfra");
        assert_eq!(files[0].base_url, "https://api.deepinfra.com/v1/openai");
        assert!(files[0].requires_auth);
        let setup = home.setup().unwrap();
        assert_eq!(
            setup.decisions["deepinfra"].host,
            "https://api.deepinfra.com"
        );
        assert_eq!(keys.get("deepinfra"), Ok(Some("secret".to_string())));

        // Removing one leaves the key the other is reached with.
        let mut person = Scripted::of(&["Decision endpoint [deepinfra]", "Remove it", "Done"]);
        run(&home, &keys, &mut person).unwrap();
        assert!(home.setup().unwrap().decisions.is_empty());
        assert_eq!(keys.get("deepinfra"), Ok(Some("secret".to_string())));
        let mut person = Scripted::of(&["✓ deepinfra", "Remove it", "Done"]);
        run(&home, &keys, &mut person).unwrap();
        assert!(home.custom().unwrap().is_empty());
        assert_eq!(keys.get("deepinfra"), Ok(None));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn what_is_not_a_name_or_a_url_or_has_no_key_is_told_and_adds_nothing() {
        let (dir, home) = home("refused");
        let keys = Held::default();
        let mut person = Scripted::of(&[
            "Add an endpoint",
            "a/b",
            "Add an endpoint",
            "exa",
            "Add an endpoint",
            "local",
            "localhost:8080",
            "Add a decision endpoint",
            "decider",
            "https://decider.invalid",
            "",
            "Done",
        ]);
        run(&home, &keys, &mut person).unwrap();
        assert!(home.custom().unwrap().is_empty());
        assert!(home.setup().unwrap().decisions.is_empty());
        assert_eq!(person.said.len(), 4, "{:?}", person.said);
        assert!(person.said[0].contains("is not a name"));
        assert!(person.said[1].contains("Exa's key"));
        assert!(person.said[2].contains("not an http or https URL"));
        assert!(person.said[3].contains("has no key"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_endpoint_without_a_key_is_reached_without_one_and_exas_key_is_stored() {
        let (dir, home) = home("keyless");
        let keys = Held::default();
        let mut person = Scripted::of(&[
            "Add an endpoint",
            "local",
            "http://127.0.0.1:8080/v1",
            "",
            "Exa [exa]",
            "search-key",
            "Done",
        ]);
        run(&home, &keys, &mut person).unwrap();
        let known = known::custom(home.custom().unwrap()).remove(0);
        assert_eq!(known.key, Key::None);
        assert!(known.provider(None).is_ok());
        assert_eq!(keys.get(EXA_KEY), Ok(Some("search-key".to_string())));
        let mut person = Scripted::of(&["✓ Exa", "Remove it", "Done"]);
        run(&home, &keys, &mut person).unwrap();
        assert_eq!(keys.get(EXA_KEY), Ok(None));
        let _ = std::fs::remove_dir_all(dir);
    }
}

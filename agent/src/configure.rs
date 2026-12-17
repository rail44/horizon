//! `rad-agent configure`: asks a person which providers the agent's models
//! are of and for their keys, in the terminal it is run in
//! (docs/provider-configuration.md). It turns a built-in provider on or
//! off, writes the file of an endpoint that is not built in, names a
//! decision endpoint, and stores each one's key, and the keys the agent's
//! parts take, in the keystore (or, where that is not reached and the
//! person says so, in a file beside what is set up). An ACP
//! client that runs an agent's login in a terminal is told of it as the
//! agent's one authentication method.

use crate::keys::{Kept, KeyFile, Keys};
use crate::parts::KeyTaken;
use crate::provider::known::{self, Definition, Key};
use crate::provider::setup::{DecisionEndpoint, Home};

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
    /// A key one of the agent's parts takes.
    PartKey(&'static KeyTaken),
    AddEndpoint,
    AddDecision,
    Done,
}

/// The keys as what is set up keeps them: in `keystore`, or in the file
/// beside it once a person has said so.
struct Stored<'a> {
    home: &'a Home,
    keystore: &'a dyn Keys,
}

impl Stored<'_> {
    fn file(&self) -> Result<KeyFile, String> {
        let file = self.home.keys_file();
        file.map(KeyFile)
            .ok_or_else(|| "there is no config directory".to_string())
    }

    /// Where the keys are kept now: the file, when that is said.
    fn kept(&self) -> Result<Option<KeyFile>, String> {
        match self.home.setup()?.keys {
            Kept::File => self.file().map(Some),
            Kept::Keystore => Ok(None),
        }
    }

    /// Whether a key of `name` is stored. One that is not read is not.
    fn has(&self, name: &str) -> bool {
        let key = match self.kept() {
            Ok(Some(file)) => file.get(name),
            Ok(None) => self.keystore.get(name),
            Err(why) => Err(why),
        };
        matches!(key, Ok(Some(key)) if !key.is_empty())
    }

    /// Stores the key of `name`. Where the keystore does not take it, the
    /// person is asked whether a file keeps the keys from now on.
    fn set(&self, ask: &mut dyn Ask, name: &str, key: &str) -> Result<(), String> {
        if let Some(file) = self.kept()? {
            return file.set(name, key);
        }
        let Err(why) = self.keystore.set(name, key) else {
            return self.touch();
        };
        let file = self.file()?;
        let choices = [
            format!(
                "Keep the keys in {} instead, which only you read",
                file.0.display()
            ),
            "Do not store the key".to_string(),
        ];
        let unstored = format!("The key is not stored: {why}");
        if ask.pick(&unstored, &choices)? != Some(0) {
            return Err(unstored);
        }
        let mut setup = self.home.setup()?;
        setup.keys = Kept::File;
        self.home.save(&setup)?;
        file.set(name, key)
    }

    fn remove(&self, name: &str) -> Result<(), String> {
        match self.kept()? {
            Some(file) => file.remove(name),
            None => {
                self.keystore.remove(name)?;
                self.touch()
            }
        }
    }

    /// Writes `providers.toml` again: a key the keystore keeps changes no
    /// file of its own, and the agent reads the change in the files it
    /// watches.
    fn touch(&self) -> Result<(), String> {
        if self.home.providers_file().is_none() {
            return Ok(());
        }
        let setup = self.home.setup()?;
        self.home.save(&setup)
    }
}

/// Asks until the person is done; why it stopped before that. `keystore`
/// is the operating system's.
pub fn run(home: &Home, keystore: &dyn Keys, ask: &mut dyn Ask) -> Result<(), String> {
    let keys = &Stored { home, keystore };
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
            Line::PartKey(taken) => part_key(keys, ask, taken),
            Line::AddEndpoint => add_endpoint(home, keys, ask),
            Line::AddDecision => add_decision(home, keys, ask),
        };
        // What was asked and not done is told, and the list is shown again.
        if let Err(why) = done {
            ask.say(&why);
        }
    }
}

/// The list: what is set up first, then the keys the agent's parts take,
/// then what adds something, then the built-in providers that are off.
fn lines(home: &Home, keys: &Stored) -> Result<Vec<(String, Line)>, String> {
    let setup = home.setup()?;
    let files = known::custom(home.custom()?);
    let stored = |name: &str| keys.has(name);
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
    for taken in crate::assembly::keys() {
        let kept_as = taken.kept_as();
        let mark = if stored(&kept_as) { "✓ " } else { "  " };
        let shown = format!("{mark}{} [{kept_as}] — {}", taken.display, taken.about);
        lines.push((shown, Line::PartKey(taken)));
    }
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
fn ask_key(keys: &Stored, ask: &mut dyn Ask, name: &str, shown: &str) -> Result<bool, String> {
    let stored = keys.has(name);
    let keeps = match stored {
        true => " (Enter keeps the one that is stored)",
        false => "",
    };
    let key = ask.secret(&format!("Key of {shown}{keeps}"))?;
    if key.is_empty() {
        return Ok(stored);
    }
    keys.set(ask, name, &key)?;
    Ok(true)
}

/// Forgets the key of `name`, unless something else set up is named so.
fn forget_key(home: &Home, keys: &Stored, name: &str) -> Result<(), String> {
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
    keys: &Stored,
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

fn decision(home: &Home, keys: &Stored, ask: &mut dyn Ask, name: &str) -> Result<(), String> {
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

fn part_key(keys: &Stored, ask: &mut dyn Ask, taken: &KeyTaken) -> Result<(), String> {
    let kept_as = taken.kept_as();
    if keys.has(&kept_as) && matches!(change(ask, taken.display, true)?, Some(Change::Remove)) {
        keys.remove(&kept_as)?;
        ask.say(&format!(
            "{}'s key is removed: {}.",
            taken.display, taken.without
        ));
        return Ok(());
    }
    ask_key(keys, ask, &kept_as, taken.display)?;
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
    if let Some(taken) = (crate::assembly::keys().into_iter()).find(|key| key.kept_as() == name) {
        return Err(format!(
            "`{name}` is the name {}'s key is stored under.",
            taken.display
        ));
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

fn add_endpoint(home: &Home, keys: &Stored, ask: &mut dyn Ask) -> Result<(), String> {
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
        keys.set(ask, &name, &key)?;
    }
    config.requires_auth = keys.has(&name);
    home.save_custom(&config)?;
    ask.say(&format!(
        "{name} is added: name it as `{name}` in config.toml's model pairs."
    ));
    Ok(())
}

fn add_decision(home: &Home, keys: &Stored, ask: &mut dyn Ask) -> Result<(), String> {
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
            "rad-agent-configure-{about}-{}",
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
            "web_search.exa",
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
    fn a_key_the_keystore_keeps_writes_providers_toml_again() {
        let (dir, home) = home("keystore-touch");
        let keys = Held::default();
        // A key kept in the keystore changes no file of its own: the file
        // beside it is written again, so that the agent sees the change.
        let mut person = Scripted::of(&["Exa [web_search.exa]", "search-key", "Done"]);
        run(&home, &keys, &mut person).unwrap();
        assert_eq!(
            keys.get("web_search.exa"),
            Ok(Some("search-key".to_string()))
        );
        assert!(dir.join("providers.toml").exists());
        // So is one that is removed.
        std::fs::remove_file(dir.join("providers.toml")).unwrap();
        let mut person = Scripted::of(&["✓ Exa", "Remove it", "Done"]);
        run(&home, &keys, &mut person).unwrap();
        assert_eq!(keys.get("web_search.exa"), Ok(None));
        assert!(dir.join("providers.toml").exists());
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
            "Exa [web_search.exa]",
            "search-key",
            "Done",
        ]);
        run(&home, &keys, &mut person).unwrap();
        let known = known::custom(home.custom().unwrap()).remove(0);
        assert_eq!(known.key, Key::None);
        assert!(known.provider(None).is_ok());
        assert_eq!(
            keys.get("web_search.exa"),
            Ok(Some("search-key".to_string()))
        );
        let mut person = Scripted::of(&["✓ Exa", "Remove it", "Done"]);
        run(&home, &keys, &mut person).unwrap();
        assert_eq!(keys.get("web_search.exa"), Ok(None));
        assert!(
            person.said[0].contains("public search"),
            "{:?}",
            person.said
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A keystore that is not there, as on a machine reached over SSH.
    struct Unreached;

    impl Keys for Unreached {
        fn get(&self, _name: &str) -> Result<Option<String>, String> {
            Err("the keystore: no such service".to_string())
        }

        fn set(&self, _name: &str, _key: &str) -> Result<(), String> {
            Err("the keystore: no such service".to_string())
        }

        fn remove(&self, _name: &str) -> Result<(), String> {
            Err("the keystore: no such service".to_string())
        }
    }

    #[test]
    fn where_the_keystore_is_not_reached_a_file_keeps_the_keys_once_the_person_says_so() {
        let (dir, home) = home("unreached");
        // Asked, and refusing: nothing is stored or turned on.
        let mut person = Scripted::of(&["[deepseek]", "secret", "Do not store", "Done"]);
        run(&home, &Unreached, &mut person).unwrap();
        assert!(home.setup().unwrap().enabled.is_empty());
        assert!(!dir.join("keys.toml").exists());
        assert!(
            person.said[0].contains("no such service"),
            "{:?}",
            person.said
        );

        // Saying so: the key is in the file, and the next is put there
        // unasked.
        let mut person = Scripted::of(&[
            "[deepseek]",
            "secret",
            "Keep the keys in",
            "[groq]",
            "other",
            "Done",
        ]);
        run(&home, &Unreached, &mut person).unwrap();
        let setup = home.setup().unwrap();
        assert_eq!(setup.keys, Kept::File);
        assert_eq!(setup.enabled, ["deepseek", "groq"]);
        let keys = crate::keys::of(&home, &setup, &Unreached);
        assert_eq!(keys.get("deepseek"), Ok(Some("secret".to_string())));
        assert_eq!(keys.get("groq"), Ok(Some("other".to_string())));

        // It is listed as keyed, and removed with its key.
        let mut person = Scripted::of(&["✓ DeepSeek", "Remove it", "Done"]);
        run(&home, &Unreached, &mut person).unwrap();
        assert_eq!(keys.get("deepseek"), Ok(None));
        let _ = std::fs::remove_dir_all(dir);
    }
}

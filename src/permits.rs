//! What an extension reaches outside the page, and whether it may
//! (`docs/extension-boundary-design.md`, "What an extension reaches
//! outside, and who permits it"): a fetch from a host, or a start of a
//! program. Its manifest says what it reaches; its person permits each
//! host and each program, in `config.toml`'s `[grants.extension.<name>]`
//! or when the shell asks, and what is permitted when asked is written
//! there.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use horizon_config::RawExtensionGrant;

/// The two kinds of what an extension reaches for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Fetch,
    Start,
}

impl Kind {
    /// The key of `[grants.extension.<name>]` it is kept under.
    fn key(self) -> &'static str {
        match self {
            Self::Fetch => "fetch",
            Self::Start => "start",
        }
    }

    /// What `grant` permits of it.
    fn of(self, grant: &mut RawExtensionGrant) -> &mut Vec<String> {
        match self {
            Self::Fetch => &mut grant.fetch,
            Self::Start => &mut grant.start,
        }
    }
}

/// Something an extension reaches for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reach {
    /// What `url` names, fetched from `host`.
    Fetch { url: String, host: String },
    /// A process of `command`: its program, then its arguments.
    Start { command: Vec<String> },
}

impl Reach {
    /// A fetch of `url`, or why it is none: its host is what it is
    /// permitted by.
    pub fn fetch(url: &str) -> Result<Self, String> {
        let rest = (url.strip_prefix("https://"))
            .ok_or_else(|| format!("{url}: only https is fetched"))?;
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        let host = authority.rsplit('@').next().unwrap_or_default();
        let host = host.split(':').next().unwrap_or_default();
        if host.is_empty() {
            return Err(format!("{url}: no host"));
        }
        Ok(Self::Fetch {
            url: url.to_string(),
            host: host.to_ascii_lowercase(),
        })
    }

    /// What it is permitted by: the host's name, or the program's as the
    /// command writes it.
    pub fn named(&self) -> &str {
        match self {
            Self::Fetch { host, .. } => host,
            Self::Start { command } => command.first().map_or("", String::as_str),
        }
    }

    /// Whether `other` is permitted, or refused, by the answer for this:
    /// the same host fetched from, or the same program started.
    pub fn answered_with(&self, other: &Reach) -> bool {
        self.kind() == other.kind() && self.named() == other.named()
    }

    /// The file a start's program is, where it is found.
    pub fn program(&self) -> Option<PathBuf> {
        match self {
            Self::Fetch { .. } => None,
            Self::Start { .. } => {
                let located = crate::process::located(Path::new(self.named()));
                located.is_file().then_some(located)
            }
        }
    }

    fn kind(&self) -> Kind {
        match self {
            Self::Fetch { .. } => Kind::Fetch,
            Self::Start { .. } => Kind::Start,
        }
    }
}

/// What an extension's manifest says it reaches (`access`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Declared {
    /// The hosts it fetches from; `*`, any.
    pub fetch: Vec<String>,
    /// Whether it starts programs.
    pub start: bool,
}

/// How a reach stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Standing {
    Permitted,
    /// Its person has not been asked.
    Unasked,
    /// The manifest does not say it: why.
    Unsaid(String),
}

/// What each extension is permitted: the configuration's, and what was
/// permitted since.
#[derive(Debug, Default)]
pub struct Permits {
    granted: Mutex<BTreeMap<String, RawExtensionGrant>>,
    /// The configuration's file, where what is permitted is written; none,
    /// it is kept for as long as this is.
    file: Option<PathBuf>,
}

impl Permits {
    /// What `granted` permits, with what is permitted later written to
    /// `file`.
    pub fn new(granted: &BTreeMap<String, RawExtensionGrant>, file: Option<PathBuf>) -> Self {
        Self {
            granted: Mutex::new(granted.clone()),
            file,
        }
    }

    /// What the configuration permits now, in place of what it did: what
    /// was permitted since is in it, written there.
    pub fn set(&self, granted: &BTreeMap<String, RawExtensionGrant>) {
        *self.granted.lock().unwrap() = granted.clone();
    }

    /// How `reach` stands for `extension`, whose manifest says `declared`.
    pub fn standing(&self, extension: &str, declared: &Declared, reach: &Reach) -> Standing {
        let named = reach.named();
        let said = match reach {
            Reach::Fetch { host, .. } => {
                (declared.fetch.iter()).any(|said| said == host || said == "*")
            }
            Reach::Start { .. } => declared.start && !named.is_empty(),
        };
        if !said {
            return Standing::Unsaid(match reach {
                Reach::Fetch { host, .. } => {
                    format!("{host} is not in this plugin's access.fetch")
                }
                Reach::Start { .. } => "this plugin's access does not say it starts".to_string(),
            });
        }
        let granted = self.granted.lock().unwrap();
        let permitted = granted.get(extension).is_some_and(|grant| match reach {
            Reach::Fetch { .. } => grant.fetch.iter().any(|host| host == named),
            Reach::Start { .. } => grant.start.iter().any(|program| program == named),
        });
        match permitted {
            true => Standing::Permitted,
            false => Standing::Unasked,
        }
    }

    /// `extension`'s person permits `reach`: it is permitted from now, and
    /// written to the configuration. An error is why it was not written;
    /// it is permitted all the same, for as long as this is.
    pub fn permit(&self, extension: &str, reach: &Reach) -> Result<(), String> {
        let named = reach.named().to_string();
        {
            let mut granted = self.granted.lock().unwrap();
            let grant = granted.entry(extension.to_string()).or_default();
            let list = reach.kind().of(grant);
            if !list.contains(&named) {
                list.push(named.clone());
            }
        }
        match &self.file {
            Some(file) => write(file, extension, reach.kind(), &named, true),
            None => Ok(()),
        }
    }

    /// What `extension` is permitted now.
    pub fn granted(&self, extension: &str) -> RawExtensionGrant {
        let granted = self.granted.lock().unwrap();
        granted.get(extension).cloned().unwrap_or_default()
    }

    /// Takes back that `extension` is permitted the host or the program
    /// `named`: its person is asked when it reaches for it next. An error
    /// is why the configuration still permits it; it is taken back all the
    /// same, for as long as this is.
    pub fn revoke(&self, extension: &str, kind: Kind, named: &str) -> Result<(), String> {
        if let Some(grant) = self.granted.lock().unwrap().get_mut(extension) {
            kind.of(grant).retain(|permitted| permitted != named);
        }
        match &self.file {
            Some(file) => write(file, extension, kind, named, false),
            None => Ok(()),
        }
    }
}

/// Has `[grants.extension.<extension>]`'s list of `kind` include `named`,
/// or not, in the configuration at `file`, made if it is not there, the
/// rest of the file as it was.
fn write(
    file: &Path,
    extension: &str,
    kind: Kind,
    named: &str,
    permitted: bool,
) -> Result<(), String> {
    crate::config_document::edit(file, |document| {
        let said = |error: &str| crate::config_document::said(file, &error);
        let grants = crate::config_document::table(document.as_table_mut(), "grants")
            .map_err(|error| said(&error))?;
        let extensions =
            crate::config_document::table(grants, "extension").map_err(|error| said(&error))?;
        let grant =
            crate::config_document::table(extensions, extension).map_err(|error| said(&error))?;
        let list = crate::config_document::array(grant, kind.key())
            .map_err(|error| said(&format!("grants.extension.{extension}: {error}")))?;
        crate::config_document::include(list, named, permitted);
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An empty directory of this test's own.
    fn scratch(test: &str) -> PathBuf {
        let name = format!("horizon-permits-{test}-{}", std::process::id());
        let directory = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        directory
    }

    fn start(command: &[&str]) -> Reach {
        Reach::Start {
            command: command.iter().map(|part| part.to_string()).collect(),
        }
    }

    #[test]
    fn a_fetch_is_of_an_https_url_and_named_by_its_host() {
        let reach = Reach::fetch("https://CDN.example.com:8443/registry.json?x=1").unwrap();
        assert_eq!(reach.named(), "cdn.example.com");
        assert!(Reach::fetch("http://cdn.example.com/x").is_err());
        assert!(Reach::fetch("https:///x").is_err());
        // (What is before an `@` is not the host.)
        let reach = Reach::fetch("https://cdn.example.com@other.example/x").unwrap();
        assert_eq!(reach.named(), "other.example");
    }

    #[test]
    fn what_the_manifest_does_not_say_is_refused_whatever_is_granted() {
        let granted = BTreeMap::from([(
            "agent".to_string(),
            RawExtensionGrant {
                fetch: vec!["cdn.example.com".to_string()],
                start: vec!["npx".to_string()],
            },
        )]);
        let permits = Permits::new(&granted, None);
        let fetch = Reach::fetch("https://cdn.example.com/x").unwrap();
        let none = Declared::default();
        assert!(matches!(
            permits.standing("agent", &none, &fetch),
            Standing::Unsaid(_)
        ));
        assert!(matches!(
            permits.standing("agent", &none, &start(&["npx", "x"])),
            Standing::Unsaid(_)
        ));
    }

    #[test]
    fn a_manifest_that_says_any_host_is_asked_for_each() {
        let permits = Permits::default();
        let declared = Declared {
            fetch: vec!["*".to_string()],
            start: false,
        };
        let one = Reach::fetch("https://one.example/x").unwrap();
        let other = Reach::fetch("https://other.example/x").unwrap();
        assert_eq!(
            permits.standing("agent", &declared, &one),
            Standing::Unasked
        );
        permits.permit("agent", &one).unwrap();
        assert_eq!(
            permits.standing("agent", &declared, &one),
            Standing::Permitted
        );
        assert_eq!(
            permits.standing("agent", &declared, &other),
            Standing::Unasked
        );
    }

    #[test]
    fn what_is_said_is_asked_for_until_it_is_permitted() {
        let permits = Permits::default();
        let declared = Declared {
            fetch: vec!["cdn.example.com".to_string()],
            start: true,
        };
        let fetch = Reach::fetch("https://cdn.example.com/x").unwrap();
        let npx = start(&["npx", "package"]);
        assert_eq!(
            permits.standing("agent", &declared, &fetch),
            Standing::Unasked
        );
        assert_eq!(
            permits.standing("agent", &declared, &npx),
            Standing::Unasked
        );

        permits.permit("agent", &npx).unwrap();
        assert_eq!(
            permits.standing("agent", &declared, &npx),
            Standing::Permitted
        );
        // (Another program, another extension and the fetch are not.)
        let uvx = start(&["uvx", "package"]);
        assert_eq!(
            permits.standing("agent", &declared, &uvx),
            Standing::Unasked
        );
        assert_eq!(
            permits.standing("board", &declared, &npx),
            Standing::Unasked
        );
        assert_eq!(
            permits.standing("agent", &declared, &fetch),
            Standing::Unasked
        );
    }

    #[test]
    fn what_is_permitted_is_written_to_the_configuration_and_read_back() {
        let file = scratch("written").join("config.toml");
        let before = "# Mine.\nextensions = [\"/x\"]\n\n[terminal]\nfont_size = 14.0 # kept\n";
        std::fs::write(&file, before).unwrap();
        let permits = Permits::new(&BTreeMap::new(), Some(file.clone()));
        permits.permit("agent", &start(&["npx", "a"])).unwrap();
        permits.permit("agent", &start(&["npx", "b"])).unwrap();
        permits
            .permit("agent", &Reach::fetch("https://cdn.example.com/x").unwrap())
            .unwrap();

        let written = std::fs::read_to_string(&file).unwrap();
        assert!(written.starts_with(before), "{written}");
        assert!(written.contains("[grants.extension.agent]"), "{written}");
        let config = horizon_config::parse(&written).unwrap();
        assert_eq!(config.terminal.font_size, Some(14.0));
        assert_eq!(
            config.grants.extension["agent"],
            RawExtensionGrant {
                fetch: vec!["cdn.example.com".to_string()],
                start: vec!["npx".to_string()],
            }
        );
    }

    #[test]
    fn what_is_taken_back_is_asked_for_again_and_out_of_the_configuration() {
        let file = scratch("taken-back").join("config.toml");
        let before = "[grants.extension.agent]\nstart = [\"npx\", \"uvx\"] # mine\n";
        std::fs::write(&file, before).unwrap();
        let config = horizon_config::parse(before).unwrap();
        let permits = Permits::new(&config.grants.extension, Some(file.clone()));
        let declared = Declared {
            fetch: Vec::new(),
            start: true,
        };
        permits.revoke("agent", Kind::Start, "npx").unwrap();
        let standing = |program: &str| permits.standing("agent", &declared, &start(&[program]));
        assert_eq!(standing("npx"), Standing::Unasked);
        assert_eq!(standing("uvx"), Standing::Permitted);
        assert_eq!(permits.granted("agent").start, ["uvx"]);
        let written = std::fs::read_to_string(&file).unwrap();
        assert!(written.ends_with("# mine\n"), "{written}");
        let config = horizon_config::parse(&written).unwrap();
        assert_eq!(config.grants.extension["agent"].start, ["uvx"]);
    }

    #[test]
    fn a_configuration_not_there_is_made() {
        let file = scratch("made").join("horizon").join("config.toml");
        let permits = Permits::new(&BTreeMap::new(), Some(file.clone()));
        permits.permit("agent", &start(&["npx"])).unwrap();
        let written = std::fs::read_to_string(&file).unwrap();
        assert_eq!(written, "[grants.extension.agent]\nstart = [\"npx\"]\n");
    }
}

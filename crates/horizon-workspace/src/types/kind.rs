/// What a session is: a terminal, or a session an extension hosts, named
/// by the extension (`horizon:ui/hosted-sessions`; `agent` for the agent's,
/// `docs/agent-as-extension-design.md`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum SessionKind {
    Terminal,
    Hosted(&'static str),
}

impl SessionKind {
    /// The kind of sessions the extension `name` hosts.
    pub fn hosted(name: &str) -> Self {
        static NAMES: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
        let mut names = NAMES.lock().unwrap();
        let name = match names.iter().find(|known| **known == name) {
            Some(known) => *known,
            None => {
                let kept: &'static str = Box::leak(name.to_string().into_boxed_str());
                names.push(kept);
                kept
            }
        };
        Self::Hosted(name)
    }

    /// The kind a label names: `terminal`, else the hosting extension's.
    pub fn from_label(label: &str) -> Self {
        match label {
            "terminal" => Self::Terminal,
            name => Self::hosted(name),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Terminal => "terminal",
            Self::Hosted(name) => name,
        }
    }

    /// The plugin a session of this kind is shown with.
    pub fn plugin_name(self) -> &'static str {
        self.label()
    }

    /// A pane's plugin for a session of this kind.
    pub fn plugin(self) -> super::PluginPane {
        let title = match self {
            Self::Terminal => "Terminal".to_string(),
            Self::Hosted(name) => {
                let mut letters = name.chars();
                (letters
                    .next()
                    .map(|first| first.to_uppercase().chain(letters).collect()))
                .unwrap_or_default()
            }
        };
        super::PluginPane {
            name: self.plugin_name().to_string(),
            title,
            state: serde_json::Value::Null,
        }
    }
}

//! The extensions, listed: each one enabled or not, where it is from, what
//! its manifest says it reaches, and what its person has permitted of
//! that, each to be taken back.
//!
//! The view is the shell's own, so that it is there whatever is disabled.
//! Nothing here permits anything: that is asked when an extension reaches
//! for it (`permit`).

use std::path::{Path, PathBuf};

use horizon_components::{
    Button, ButtonSize, Chip, LIST_ROW, Notice, NoticeTone, ROW_SELECTED, Switch, Tone, move_keys,
    remembered_selection,
};
use horizon_ui::commands::Command;
use horizon_ui::keys::Key;
use horizon_ui::{Accessor, Callback, Component, El, effect, el, memo, signal};

use super::Shell;
use crate::extension::Extension;
use crate::permits::Kind;
use crate::plugin::{Given, Plugin};
use crate::provided::PROVIDED;

mod styles {
    horizon_ui::css_module! {"
    .extensions { height: 100%; overflow-y: scroll; outline: none; box-sizing: border-box;
                  display: flex; flex-direction: column; gap: var(--u8);
                  padding: var(--u16); background: var(--background); color: var(--text);
                  font-family: var(--font-family); font-size: var(--body-size);
                  line-height: var(--body-line);
        .header { flex: none; padding: 0 var(--u8) var(--u8); }
        .heading { font-size: var(--t2-size); line-height: var(--t2-line); }
        .small { font-size: var(--micro-size); line-height: var(--micro-line);
                 color: var(--text-muted); }
        .extension { flex: none; display: flex; flex-direction: column; gap: var(--u4);
                     padding: var(--u8); }
        .top { display: flex; align-items: center; gap: var(--u8); }
        .title { font-weight: 600; }
        .extension.off .title { color: var(--text-disabled); }
        .name { flex: 1; min-width: 0; }
        .reach { display: flex; gap: var(--u8); font-size: var(--meta-size);
                 line-height: var(--meta-line); }
        .label { flex: none; width: calc(var(--u32) * 3); color: var(--text-muted); }
        .said { flex: 1; min-width: 0; overflow-wrap: anywhere; }
        .permitted { display: flex; align-items: center; gap: var(--u8); }
        .permitted > .what { min-width: 0; overflow-wrap: anywhere; }
    }
"}
}

/// The list of extensions as a plugin of the shell's own: its panes keep
/// nothing.
pub(super) struct ExtensionsPlugin;

impl Plugin for ExtensionsPlugin {
    const NAME: &'static str = "extensions";
    const TITLE: &'static str = "Extensions";
    type State = ();

    fn create(given: Given) -> Result<(), String> {
        given.done()
    }
}

/// One kind of what an extension reaches.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Reaches {
    label: &'static str,
    /// What its manifest says of it, a sentence each.
    said: Vec<String>,
    /// What its person has permitted, by name.
    permitted: Vec<String>,
    /// The kind of what is permitted, where it is permitted one by one.
    kind: Option<Kind>,
}

impl Reaches {
    /// What the manifest alone gives.
    fn given(label: &'static str, said: Vec<String>) -> Self {
        Self {
            label,
            said,
            permitted: Vec::new(),
            kind: None,
        }
    }
}

/// An extension, as it is listed.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Listed {
    name: &'static str,
    title: String,
    /// Where it is from, where it did not come with Horizon.
    from: Option<&'static str>,
    file: PathBuf,
    enabled: bool,
    reaches: Vec<Reaches>,
}

impl horizon_ui::Keyed for Listed {
    type Key = &'static str;

    fn key(&self) -> &'static str {
        self.name
    }
}

/// The directories `paths`, each after `does`; the root is every file.
fn directories<'a>(does: &'a str, paths: &'a [PathBuf]) -> impl Iterator<Item = String> + 'a {
    paths.iter().map(move |path| match path == Path::new("/") {
        true => format!("{does} every file (/)"),
        false => format!("{does} {}", path.display()),
    })
}

/// What a kind that is permitted one by one comes to: `declared` is what
/// the manifest says of it, none where it says nothing.
fn permitted_one_by_one(
    label: &'static str,
    kind: Kind,
    declared: Option<String>,
    permitted: Vec<String>,
) -> Option<Reaches> {
    let said = match declared {
        Some(said) => said,
        None if permitted.is_empty() => return None,
        None => "Its manifest asks for none: what is permitted has no effect.".to_string(),
    };
    Some(Reaches {
        label,
        said: vec![said],
        permitted,
        kind: Some(kind),
    })
}

/// What `extension` reaches beyond its own views, with what `shell`'s
/// person has permitted of it.
fn reaches(shell: Shell, extension: &Extension) -> Vec<Reaches> {
    let (declared, governs) = (extension.reaches(), extension.governs);
    let granted = shell.kept().permits.granted(extension.name);
    let (read, written) = (extension.reads(), extension.writes());
    let files: Vec<String> = directories("Reads", &read)
        .chain(directories("Reads and writes", &written))
        .collect();
    let hosts = match declared.fetch.as_slice() {
        [] => None,
        hosts if hosts.iter().any(|host| host == "*") => {
            Some("Fetches from any host, each once you permit it.".to_string())
        }
        hosts => Some(format!(
            "Fetches from {}, each once you permit it.",
            hosts.join(", ")
        )),
    };
    let programs =
        (declared.start).then(|| "Starts programs, each once you permit it.".to_string());
    let sessions = match (governs.sessions, governs.workspace) {
        (true, _) => Some("Reads every session, ends any, and opens terminals beside them."),
        (false, true) => Some("Reads every session's title, directory and activity."),
        (false, false) => None,
    };
    let calls: Vec<&str> = (extension.calls.iter())
        .map(|called| called.strip_prefix(PROVIDED).unwrap_or(called))
        .collect();
    let calls = (!calls.is_empty()).then(|| {
        format!(
            "Calls {}, and through each what that extension reaches.",
            calls.join(", ")
        )
    });
    let given = |label, said: Vec<String>| (!said.is_empty()).then(|| Reaches::given(label, said));
    [
        given("Files", files),
        permitted_one_by_one("Network", Kind::Fetch, hosts, granted.fetch),
        permitted_one_by_one("Programs", Kind::Start, programs, granted.start),
        given("Sessions", sessions.map(String::from).into_iter().collect()),
        given("Extensions", calls.into_iter().collect()),
        given(
            "Theme",
            (governs
                .theme
                .then(|| "Changes and saves the theme.".to_string()))
            .into_iter()
            .collect(),
        ),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// The extensions loaded, by title.
fn listed(shell: Shell) -> Vec<Listed> {
    let mut listed: Vec<Listed> = (shell.installed_extensions().iter())
        .map(|extension| Listed {
            name: extension.name,
            title: extension.title.clone(),
            from: Some(shell.extension_source(extension)).filter(|from| *from != "own"),
            file: extension.file.clone(),
            enabled: shell.extension_enabled(extension.name),
            reaches: reaches(shell, extension),
        })
        .collect();
    listed.sort_by(|a, b| (&a.title, a.name).cmp(&(&b.title, b.name)));
    listed
}

/// What the rows do.
#[derive(Clone, Copy)]
struct Acts {
    enable: Callback<(&'static str, bool)>,
    revoke: Callback<(&'static str, Kind, String)>,
    pick: Callback<&'static str>,
}

/// Builds the list over `shell`'s extensions.
pub(super) fn view(shell: Shell) -> El {
    let extensions = memo(move |_| {
        shell.extensions_taken.track();
        shell.permits_changed.track();
        listed(shell)
    });
    let (picked, set_picked) = signal(None::<&'static str>);
    let names = Accessor::from(move || {
        extensions.with(|listed| listed.iter().map(|one| one.name).collect::<Vec<_>>())
    });
    let selected = remembered_selection(names, picked);
    // Why the configuration's file was not written, the last time.
    let (failed, set_failed) = signal(None::<String>);
    let wrote = move |written: Result<(), String>| {
        set_failed.set(written.err().map(|error| {
            format!("Not written to the configuration, and so until Horizon ends: {error}")
        }));
    };
    let revoke = move |name: &'static str, kind: Kind, named: &str| {
        let revoked = shell.kept().permits.revoke(name, kind, named);
        shell.set_permits_changed.update(|changed| *changed += 1);
        revoked
    };
    let acts = Acts {
        enable: Callback::new(move |(name, enabled)| {
            wrote(shell.enable_extension(name, enabled));
        }),
        revoke: Callback::new(move |(name, kind, named): (_, _, String)| {
            wrote(revoke(name, kind, &named));
        }),
        pick: Callback::new(move |name| set_picked.set(Some(name))),
    };
    let of_selected = move || {
        let name = selected.get_untracked()?;
        extensions.with_untracked(|listed| listed.iter().find(|one| one.name == name).cloned())
    };
    let toggle = move || {
        if let Some(one) = of_selected() {
            acts.enable.run((one.name, !one.enabled));
        }
    };
    let revoke_all = move || {
        let Some(one) = of_selected() else {
            return;
        };
        let permitted = (one.reaches.iter())
            .filter_map(|reaches| Some((reaches.kind?, &reaches.permitted)))
            .flat_map(|(kind, permitted)| permitted.iter().map(move |named| (kind, named)));
        // (Each is taken back, whether or not another could be written.)
        let failed: Vec<String> = permitted
            .filter_map(|(kind, named)| revoke(one.name, kind, named).err())
            .collect();
        wrote(failed.into_iter().next().map_or(Ok(()), Err));
    };
    let step = move |by: isize| {
        let names = names.get_untracked();
        let at = selected
            .get_untracked()
            .and_then(|name| names.iter().position(|other| *other == name));
        let Some(at) = at else {
            return;
        };
        let to = at.saturating_add_signed(by).min(names.len() - 1);
        set_picked.set(Some(names[to]));
    };
    let path = (shell.kept().settings_file.as_ref()).map(|file| file.display().to_string());
    let header = el("div")
        .class(styles::HEADER)
        .child(
            el("div")
                .class(styles::HEADING)
                .text(ExtensionsPlugin::TITLE),
        )
        .children(path.map(|path| {
            el("div")
                .class(styles::SMALL)
                .text(format!("Kept in {path}"))
        }))
        .child(el("div").class(styles::SMALL).text(
            "Unasked, any extension shows an image from a file and keeps settings of its own.",
        ))
        .when(
            move || failed.with(Option::is_some),
            move || {
                Notice {
                    tone: NoticeTone::Danger,
                    text: Accessor::from(move || failed.get().unwrap_or_default()),
                }
                .view()
            },
        )
        .when(
            move || extensions.with(Vec::is_empty),
            || {
                Notice {
                    tone: NoticeTone::Muted,
                    text: "No extension has been read.".into(),
                }
                .view()
            },
        );
    el("div")
        .class(styles::EXTENSIONS)
        .attr("tabindex", "0")
        .keys(vec![
            move_keys(step),
            Key::new("space", "enable or disable", toggle),
        ])
        .commands(vec![
            Command::new("toggle-extension", "Enable or Disable Extension", toggle)
                .description("Enable the selected extension, or disable it."),
            Command::new(
                "revoke-extension-permissions",
                "Revoke Extension's Permissions",
                revoke_all,
            )
            .description(
                "Take back every host and program the selected extension has been permitted: \
                 it asks again.",
            ),
        ])
        .child(header)
        .children(extensions.map_keyed(move |one| row(one, selected, acts)))
}

/// Builds the row of one extension: its switch, and what it reaches.
fn row(one: Accessor<Listed>, selected: Accessor<Option<&'static str>>, acts: Acts) -> El {
    let Listed {
        name, title, from, ..
    } = one.get_untracked();
    let is_selected = move || selected.get() == Some(name);
    let top = el("div")
        .class(styles::TOP)
        .child(el("div").class(styles::TITLE).text(title.clone()))
        .child(el("div").class((styles::SMALL, styles::NAME)).text(name))
        .children(from.map(|from| Chip {
            tone: Tone::Info.into(),
            text: from.into(),
        }))
        .child(Switch {
            label: format!("{title} enabled").into(),
            on: Accessor::from(move || one.with(|one| one.enabled)),
            on_change: Callback::new(move |enabled| acts.enable.run((name, enabled))),
        });
    let reaches = Accessor::from(move || {
        one.with(|one| {
            (one.reaches.iter())
                .map(|reaches| Shown(reaches.clone()))
                .collect::<Vec<_>>()
        })
    });
    let row = el("div")
        .class((LIST_ROW, styles::EXTENSION))
        .class(move || is_selected().then_some(ROW_SELECTED))
        .class(move || one.with(|one| !one.enabled).then_some(styles::OFF))
        .on("click", move |_| acts.pick.run(name))
        .child(top)
        .when(
            move || from.is_some(),
            move || {
                el("div")
                    .class(styles::SMALL)
                    .text(move || one.with(|one| one.file.display().to_string()))
            },
        )
        .when(
            move || one.with(|one| one.reaches.is_empty()),
            || {
                el("div")
                    .class(styles::REACH)
                    .text("Its manifest asks for nothing.")
            },
        )
        .children(reaches.map_keyed(move |reaches| reach(name, reaches.get_untracked().0, acts)));
    effect(move |was: Option<bool>| {
        let now = is_selected();
        if now && was == Some(false) {
            row.scroll_into_view();
        }
        now
    });
    row
}

/// What an extension reaches of one kind, made again when any of it
/// changes.
#[derive(Clone, PartialEq)]
struct Shown(Reaches);

impl horizon_ui::Keyed for Shown {
    type Key = String;

    fn key(&self) -> String {
        format!("{:?}", self.0)
    }
}

/// Builds what the extension `name` reaches of one kind.
fn reach(name: &'static str, reaches: Reaches, acts: Acts) -> El {
    let Reaches {
        label,
        said,
        permitted,
        kind,
    } = reaches;
    let permitted = kind.into_iter().flat_map(|kind| {
        permitted.iter().map(move |named| {
            let revoked = named.clone();
            el("div")
                .class(styles::PERMITTED)
                .child(Chip {
                    tone: Tone::Success.into(),
                    text: "permitted".into(),
                })
                .child(el("span").class(styles::WHAT).text(named.clone()))
                .child(Button {
                    label: "Revoke".into(),
                    size: ButtonSize::Small,
                    on_press: Some(Callback::new(move |()| {
                        acts.revoke.run((name, kind, revoked.clone()));
                    })),
                    ..Default::default()
                })
        })
    });
    el("div")
        .class(styles::REACH)
        .child(el("div").class(styles::LABEL).text(label))
        .child(
            el("div")
                .class(styles::SAID)
                .children(said.into_iter().map(|said| el("div").text(said)))
                .children(permitted.collect::<Vec<_>>()),
        )
}

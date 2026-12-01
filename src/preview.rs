//! A preview: an extension still being written, shown from its
//! component's file in a pane of this shell
//! (`docs/preview-pane-design.md`).
//!
//! The pane shows the extension's view, made on what the pane was given
//! for it, and reads the component again when it is built again or when
//! asked to. The component is compiled off the UI thread; what the pane
//! showed stays until the new one is ready. The extension is this pane's
//! alone: one of its name the shell has loaded stays as it is, and the
//! extension's commands are not carried out here.
//!
//! An extension that traps is let go of, and the pane says what it said.
//! It traps when it takes more memory than [`MEMORY_LIMIT`], or a call
//! into it goes on for longer than [`CALL_LIMIT`].

use horizon_ui::Accessor;
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use horizon_ui::blitz_dom::NodeId;
use horizon_ui::{Component, El, each_layout, el};
use horizon_ui::{Resource, effect};

use crate::background::Background;
use crate::extension::Extension;
use crate::plugin::{Command, Mounted, Plugin as PanePlugin};
use crate::plugin_host::{Asks, Failure, Limits};
#[cfg(doc)]
use crate::plugin_host::{CALL_LIMIT, MEMORY_LIMIT};
use crate::wake::Wake;
use crate::watch;

const NO_PREVIEW: &str = "No preview. `horizon new preview <extension.wasm>` shows one here.";

mod styles {
    horizon_ui::css_module! {"
    .preview { height: 100%; min-height: 0; display: flex; flex-direction: column;
               background: var(--background); color: var(--text); }
    .preview > .shown { flex: 1; min-height: 0; display: flex; flex-direction: column; }
    .preview .failed { padding: var(--u16); color: var(--danger);
                       font-size: var(--meta-size); line-height: var(--meta-line);
                       white-space: pre-wrap; }
    .preview > .empty, .preview > .loading {
        padding: var(--u16); color: var(--text-muted);
        font-size: var(--meta-size); line-height: var(--meta-line); }
"}
}

/// What a preview pane shows: an extension's component, and what its
/// pane is made from.
#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Deserialize, serde::Serialize)]
pub struct Target {
    pub path: PathBuf,
    /// What the extension's pane is made from, as it was typed.
    #[serde(default)]
    pub arguments: Vec<String>,
    /// Where a file among the arguments is a path from.
    #[serde(default)]
    pub directory: PathBuf,
}

/// A target is what it is: another is another preview.
impl horizon_ui::Keyed for Target {
    type Key = Self;

    fn key(&self) -> Self {
        self.clone()
    }
}

/// What a target's path was read as.
type Built = Arc<Extension>;

/// Reads the extension whose component is at `path`.
fn build(path: &std::path::Path) -> Result<Built, String> {
    Extension::load(path).map(Arc::new)
}

/// A target as last read, which read of it it was, and what it was read
/// as or why it could not be.
type Read = (Target, u32, Result<Built, String>);

/// What a preview pane keeps: what it was given to show, and that as
/// last read. Its commands change it; the view ([`PreviewView`]) is given
/// it and follows it.
#[derive(Clone, Copy)]
pub struct Preview {
    /// What the pane is given to show: it follows it.
    target: Accessor<Option<Target>>,
    /// The target as last read: compiled off the UI thread.
    read: Resource<Option<Read>>,
}

impl Preview {
    /// A preview, empty until it is given a target. `background` is where
    /// the file is compiled, and `wake` what a change of the file wakes:
    /// a build that replaces the file is read again.
    pub fn new(
        // What to show: the preview follows it.
        target: Accessor<Option<Target>>,
        background: Background,
        wake: Wake,
    ) -> Self {
        // Each read counted, so that a file read again is shown again.
        let reads = Rc::new(Cell::new(0u32));
        let read = target.load(move |target| {
            let compiled = target.clone().map(|target| {
                let path = target.path.clone();
                (target, background.run(move || build(&path)))
            });
            let read = reads.get() + 1;
            reads.set(read);
            async move {
                let (target, compiled) = compiled?;
                Some((target, read, compiled.await))
            }
        });
        let preview = Preview { target, read };
        // The file is watched.
        let changed = watch::Changed::default();
        let noted = changed.clone();
        effect(move |_| {
            let path = target.get().map(|target| target.path);
            path.and_then(|path| watch::on(path, noted.clone(), wake.clone()))
        });
        // (A change is taken as the file settles, with each layout.)
        each_layout(move |_| {
            if changed.settled() {
                preview.execute(PreviewCommand::Reload);
            }
        });
        preview
    }

    pub fn execute(&self, command: PreviewCommand) {
        match command {
            PreviewCommand::Reload => self.read.refetch(),
        }
    }
}

/// Where what was read is shown, and what it said if it could not be.
fn stage() -> (El, Failure) {
    let failed = Failure::new();
    let root = el("div").class(styles::SHOWN).when(
        move || failed.said.get().is_some(),
        move || {
            el("div")
                .class(styles::FAILED)
                .text(move || failed.said.get().unwrap_or_default())
        },
    );
    (root, failed)
}

/// The view of the extension read for `target`, made on what the target
/// gives for it, or what was said in place of it.
fn shown(built: Result<Built, String>, target: &Target, limits: Limits, wake: Wake) -> El {
    let (root, failed) = stage();
    let mounted = built.and_then(|extension| {
        let name = extension.name;
        let mut given = crate::plugin::Given {
            arguments: target.arguments.clone(),
            named: Default::default(),
            directory: target.directory.clone(),
        };
        let running = extension.instantiate_within(Asks::default(), limits, wake, failed)?;
        let state = extension.created_from(&running, &mut given)?;
        given.done().map_err(|error| format!("`{name}`: {error}"))?;
        let node = running.mount(state.as_deref())?;
        running.follow();
        Ok(node)
    });
    match mounted {
        Ok(node) => _ = root.child(El(NodeId::from_u64(node))),
        Err(error) => failed.set.update(|failed| _ = failed.get_or_insert(error)),
    }
    root
}

/// A preview pane's view, over the preview it keeps: `limits` is how far
/// the extension may go before it is ended, and `wake` what the
/// extension's work wakes.
pub struct PreviewView {
    pub preview: Preview,
    pub limits: Limits,
    pub wake: Wake,
}

impl Component for PreviewView {
    fn view(self) -> El {
        let PreviewView {
            preview: state,
            limits,
            wake,
        } = self;
        view(state, limits, wake)
    }
}

fn view(state: Preview, limits: Limits, wake: Wake) -> El {
    // Whether what is shown is not yet what was asked for.
    let reading = move || state.target.with(Option::is_some) && state.read.loading();
    // The pane given the keys has them on itself: they go on to what the
    // plugin shows, as the pane is given them, or as the plugin is placed
    // in a pane that has them. (What is shown now, for the keys to be
    // handed to: an element, not something read as it changes.)
    let root = el("div").class(styles::PREVIEW).attr("tabindex", "0");
    let has_focus = root.has_focus();
    let placed = Rc::new(Cell::new(None::<El>));
    let shown_now = placed.clone();
    root.on("focusin", move |event| {
        if event.target == root.0
            && let Some(shown) = shown_now.get()
        {
            shown.focus_within();
        }
    });
    root.when(
        move || state.target.with(Option::is_none),
        || el("div").class(styles::EMPTY).text(NO_PREVIEW),
    )
    .when(reading, move || {
        el("div").class(styles::LOADING).text(move || {
            let file = (state.target.get())
                .and_then(|target| Some(target.path.file_name()?.to_string_lossy().into_owned()));
            format!("Loading {}…", file.unwrap_or_default())
        })
    })
    // What was read last stays until the next is ready.
    .children(
        Accessor::from(move || {
            (state.read)
                .with(|read| {
                    read.and_then(Option::as_ref)
                        .map(|(target, reads, _)| (target.clone(), *reads))
                })
                .into_iter()
                .collect::<Vec<_>>()
        })
        .map_keyed(move |item| {
            let (target, _) = &item.get();
            let built = (state.read).with_untracked(|read| {
                read.and_then(Option::as_ref)
                    .map(|(_, _, built)| built.clone())
            });
            let shown = shown(
                built.unwrap_or_else(|| Err("nothing was read".to_string())),
                target,
                limits,
                wake.clone(),
            );
            placed.set(Some(shown));
            if has_focus.get_untracked() {
                shown.focus_within();
            }
            shown
        }),
    )
}

/// The preview as a plugin: a pane keeps what it shows, and comes back
/// on it.
pub struct PreviewPlugin {
    pub background: Background,
    pub wake: Wake,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PreviewCommand {
    Reload,
}

impl PanePlugin for PreviewPlugin {
    const NAME: &'static str = "preview";
    const TITLE: &'static str = "Preview";
    type State = Option<Target>;
    type Command = PreviewCommand;
    type Asked = std::convert::Infallible;

    fn commands() -> Vec<Command<PreviewCommand>> {
        vec![Command {
            name: "reload-preview",
            title: "Reload Preview",
            description: "Read the active preview pane's extension from disk again.",
            destructive: false,
            command: PreviewCommand::Reload,
        }]
    }

    /// An extension's component, and what the extension's pane is made
    /// from.
    fn create(mut given: crate::plugin::Given) -> Result<Option<Target>, String> {
        let path = given.file("an extension's component")?;
        let arguments = std::mem::take(&mut given.arguments);
        let directory = given.directory.clone();
        given.done()?;
        Ok(Some(Target {
            path,
            arguments,
            directory,
        }))
    }

    fn mount(
        self,
        target: Option<Target>,
        _: horizon_ui::Callback<std::convert::Infallible>,
    ) -> Mounted<PreviewCommand> {
        let preview = Preview::new(Accessor::value(target), self.background, self.wake.clone());
        Mounted {
            view: PreviewView {
                preview,
                limits: Limits::default(),
                wake: self.wake,
            }
            .view(),
            run: horizon_ui::Callback::new(move |command| preview.execute(command)),
            enabled: None,
        }
    }
}

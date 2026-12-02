//! The file a new pane of an extension is made on: found by typing among
//! the files under the directory the cursor's pane works in (the one the
//! shell was started in, when its pane has no session or there is no
//! pane), and handed to the extension, whose answer is the pane's state.

use horizon_ui::{Callback, Component, El, el};
use horizon_workspace::PluginPane;
use std::path::{Path, PathBuf};

use super::{Placement, Shell, plugins};
use crate::finder::{Finder, Source};

impl Shell {
    /// Where a pane asked for here is asked for: the directory the session
    /// under the cursor works in, or else the shell's own. The files to
    /// find are listed from it.
    pub(super) fn working_directory(&self) -> PathBuf {
        let working = self.model.with_untracked(|model| {
            let session = model.pane_session_id(model.cursor_pane_id()?)?;
            model.session_directory(session).map(Path::to_path_buf)
        });
        working
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_default()
    }
}

pub(super) fn view(
    shell: Shell,
    extension: &'static str,
    view: &'static str,
    placement: Placement,
) -> El {
    let Some(extension) = plugins::extension(extension) else {
        return el("div");
    };
    let Some(types) = extension.file_asked_for(view).map(<[String]>::to_vec) else {
        return el("div");
    };
    let root = shell.working_directory();
    let finder = Finder {
        source: Source::under(root.clone(), types, shell.kept().wake.clone()),
        picked: Callback::new(move |path: String| {
            shell.set_modal.set(None);
            match shell.created_on(&extension, view, Some(root.join(path)), &root) {
                Ok(state) => shell.create_plugin(
                    PluginPane {
                        name: extension.view_name(view).to_string(),
                        title: (extension.view(Some(view)))
                            .map_or_else(|| extension.title.clone(), |view| view.title.clone()),
                        state: state.map_or(serde_json::Value::Null, serde_json::Value::String),
                    },
                    placement,
                ),
                Err(error) => {
                    eprintln!("horizon: {}: {error}", extension.name);
                    shell.focus_active();
                }
            }
        }),
    };
    finder.view()
}

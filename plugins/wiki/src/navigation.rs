//! Which page a pane shows, and the pages left by following links to it:
//! the pane's, which it hands the view to show and changes as the view
//! tells it a link was followed or the way back taken.

use std::path::PathBuf;

use horizon_ui::reactive_graph::signal::{ReadSignal, WriteSignal, signal};
use horizon_ui::reactive_graph::traits::{GetUntracked, Set, Update, With};

#[derive(Clone, Copy)]
pub struct Navigation {
    pub path: ReadSignal<Option<PathBuf>>,
    set_path: WriteSignal<Option<PathBuf>>,
    /// The files left by following links, most recent last.
    history: ReadSignal<Vec<PathBuf>>,
    set_history: WriteSignal<Vec<PathBuf>>,
}

impl Navigation {
    /// At `path`, with no way back.
    pub fn new(path: Option<PathBuf>) -> Self {
        let (path, set_path) = signal(path);
        let (history, set_history) = signal(Vec::new());
        Self {
            path,
            set_path,
            history,
            set_history,
        }
    }

    /// Whether there is a page to go back to.
    pub fn can_go_back(&self) -> bool {
        self.history.with(|history| !history.is_empty())
    }

    /// Goes to `path` from the page shown, which is the way back.
    pub fn follow(&self, path: PathBuf) {
        if let Some(current) = self.path.get_untracked() {
            self.set_history.update(|history| history.push(current));
        }
        self.set_path.set(Some(path));
    }

    /// Goes back to the page a link was followed from, if there is one.
    pub fn back(&self) {
        let mut previous = None;
        self.set_history.update(|history| previous = history.pop());
        if let Some(previous) = previous {
            self.set_path.set(Some(previous));
        }
    }
}

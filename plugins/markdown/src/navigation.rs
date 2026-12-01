//! Which file a pane shows, and the files left by following links to it:
//! the pane's, which it hands the view to show and changes as the view
//! tells it a link was followed or the way back taken.

use std::path::PathBuf;

use horizon_ui::{Accessor, Callback, Setter, signal};

#[derive(Clone, Copy)]
pub struct Navigation {
    /// The file shown: the pane's state.
    pub path: Accessor<Option<PathBuf>>,
    /// Told the file to show.
    go: Callback<PathBuf>,
    /// The files left by following links, most recent last.
    history: Accessor<Vec<PathBuf>>,
    set_history: Setter<Vec<PathBuf>>,
}

impl Navigation {
    /// At `path`, which `go` is told to move, with no way back.
    pub fn new(path: Accessor<Option<PathBuf>>, go: Callback<PathBuf>) -> Self {
        let (history, set_history) = signal(Vec::new());
        Self {
            path,
            go,
            history,
            set_history,
        }
    }

    /// Whether there is a file to go back to.
    pub fn can_go_back(&self) -> bool {
        self.history.with(|history| !history.is_empty())
    }

    /// Goes to `path` from the file shown, which is the way back.
    pub fn follow(&self, path: PathBuf) {
        if let Some(current) = self.path.get_untracked() {
            self.set_history.update(|history| history.push(current));
        }
        self.go.run(path);
    }

    /// Goes back to the file a link was followed from, if there is one.
    pub fn back(&self) {
        let mut previous = None;
        self.set_history.update(|history| previous = history.pop());
        if let Some(previous) = previous {
            self.go.run(previous);
        }
    }
}

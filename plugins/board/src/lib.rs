//! The board, an extension: the task list and one task's thread, as two
//! views over a project's store (`docs/board-as-extension-design.md`).
//! Neither holds the other: the list shows a task's thread beside itself
//! (`guest::show`), and a split puts them side by side.
//!
//! The store is the project's `events.jsonl` in Horizon's own data, which
//! this extension's instance is the one writer of (`horizon_board::Store::own`):
//! a view writes, then reads again, and reads again too when the file is
//! written by whoever else writes it.
//!
//! What the views decide from has no UI in it (`model`, `activity`,
//! `chrome`, `measure`): the tree order, folding, the selection, where a
//! dragged row lands, the key maps and the fixed labels. Those build for
//! any target, and are tested where the workspace is; the views are a
//! guest's.

pub mod activity;
pub mod chrome;
pub mod measure;
pub mod model;

#[cfg(target_family = "wasm")]
mod list;
#[cfg(target_family = "wasm")]
mod thread;
#[cfg(target_family = "wasm")]
mod views;

#[cfg(target_family = "wasm")]
#[horizon_ui::plugin(
    name = "board",
    title = "Board",
    access(read = ["/"], write = ["{data}/board"]),
    uses = ["session-control.show", "workspace.workspace"]
)]
mod board {
    #[command(
        title = "Open Board",
        description = "Open the board of the project the active session works in, in a new tab."
    )]
    // (Each of these reads or writes a file before it answers: `async`, as
    // an export that is not may not wait on one.)
    pub async fn open_board() -> Result<String, String> {
        crate::views::open_board().map(|()| String::new())
    }

    /// Writes `request` (a `horizon_board::write::Request`, as JSON) to
    /// the board of `project` (its main root), for another process: the
    /// command line and the MCP tools hand their writes here, this instance
    /// being the board's one writer. Answers the `Reply`, as JSON.
    #[command(
        title = "Write to a Board",
        description = "Write what another process asks to a project's board."
    )]
    pub async fn write(project: String, request: String) -> Result<String, String> {
        crate::views::write(&project, &request)
    }

    /// The tasks of a project's board.
    #[view(
        pane,
        title = "Board",
        icon = "../../crates/horizon-components/icons/phosphor/kanban.svg"
    )]
    pub mod list {
        use horizon_ui::{Accessor, Component, El};

        /// What a pane keeps: the project whose board it shows, by its
        /// main root.
        #[derive(Clone)]
        pub struct State {
            pub project: String,
        }

        pub struct List {
            pub state: Accessor<State>,
        }

        impl Component for List {
            fn view(self) -> El {
                let project = self.state.with_untracked(|state| state.project.clone());
                crate::views::list(project)
            }
        }

        /// The board of the project the pane was asked for in.
        #[create]
        pub async fn create(directory: WorkingDirectory) -> Result<State, String> {
            crate::views::project_of(&directory.path()).map(|project| State { project })
        }
    }

    /// One task's thread.
    #[view(
        pane,
        title = "Thread",
        icon = "../../crates/horizon-components/icons/phosphor/chat-circle-text.svg"
    )]
    pub mod thread {
        use horizon_ui::{Accessor, Component, El};

        /// What a pane keeps: the project and the task it is on.
        #[derive(Clone)]
        pub struct State {
            pub project: String,
            pub task: u64,
        }

        pub struct Thread {
            pub state: Accessor<State>,
        }

        impl Component for Thread {
            fn view(self) -> El {
                let (project, task) = self
                    .state
                    .with_untracked(|state| (state.project.clone(), state.task));
                crate::views::thread(project, task)
            }
        }

        /// The thread of the task numbered `task` of the board of the
        /// project the pane was asked for in.
        #[create]
        pub async fn create(task: String, directory: WorkingDirectory) -> Result<State, String> {
            let task =
                (task.parse()).map_err(|_| format!("a task's number is needed, not `{task}`"))?;
            let project = crate::views::project_of(&directory.path())?;
            Ok(State { project, task })
        }
    }
}

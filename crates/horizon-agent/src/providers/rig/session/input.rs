//! What a session's next request takes besides its conversation: notes on
//! what changed around it (its environment, its fixed prefix), told to the
//! model with the next request; and whether an owner's stop holds back the
//! turn a finished background task would start.

use std::collections::VecDeque;

use super::state::SessionLoopState;
use crate::contract::Command;

#[derive(Default)]
pub(crate) struct Additions {
    /// A stop holds back what a finished background task would start, until
    /// the owner speaks again.
    held: bool,
    notes: Vec<String>,
}

impl Additions {
    pub(super) fn is_held(&self) -> bool {
        self.held
    }

    pub(super) fn set_held(&mut self, held: bool) {
        self.held = held;
    }

    pub(super) fn note_environment_failure(&mut self, message: String) {
        self.notes.push(format!(
            "Environment activation failed; consultation remains available: {message}"
        ));
    }

    pub(super) fn note_environment_ready(
        &mut self,
        workspace_root: &std::path::Path,
        branch: &str,
        base: &str,
    ) {
        self.notes.push(format!(
            "Environment activated: the workspace root is now {} (branch {branch}, \
             created from commit {base}). bash starts there and relative paths resolve there; \
             what you learned of the previous directory may not hold here.",
            workspace_root.display()
        ));
    }

    /// What a new environment changes in the session's fixed prefix
    /// (`environment::prefix_changes`).
    pub(super) fn note_prefix_changes(&mut self, changes: String) {
        self.notes.push(changes);
    }

    pub(super) fn has_additions(&self) -> bool {
        !self.notes.is_empty()
    }

    pub(super) fn take_additions(&mut self) -> Option<String> {
        (!self.notes.is_empty()).then(|| std::mem::take(&mut self.notes).join("\n\n"))
    }
}

impl SessionLoopState {
    /// Collects the commands that arrived, lifecycle controls first, and
    /// activates a pending environment once nothing is in flight.
    pub(super) async fn prepare_next_input(&mut self) {
        while let Ok(command) = self.commands.try_recv() {
            self.inbox.push_back(command);
        }
        self.prioritize_lifecycle_control();
        if self.inbox.is_empty() && !self.execution.has_pending_tools() {
            self.activate_environment().await;
        }
    }

    fn prioritize_lifecycle_control(&mut self) {
        // Lifecycle controls must run first, including controls observed
        // while the provider awaited an environment swap.
        if let Some(index) = self
            .inbox
            .iter()
            .position(|command| matches!(command, Command::Shutdown | Command::Cancel { .. }))
        {
            let mut preceding = VecDeque::new();
            for _ in 0..index {
                match self.inbox.pop_front().unwrap() {
                    Command::ToolCallReissued(identity) => self.note_tool_call_reissued(identity),
                    command => preceding.push_back(command),
                }
            }
            let control = self.inbox.pop_front().unwrap();
            preceding.append(&mut self.inbox);
            self.inbox = preceding;
            self.inbox.push_front(control);
        }
    }

    /// An owner's stop holds back what a finished background task would
    /// start; the owner speaking again lets it go.
    pub(super) fn hold_task_wakes(&mut self, held: bool) {
        self.additions.set_held(held);
    }

    pub(super) fn has_pending_stop(&self) -> bool {
        self.inbox
            .iter()
            .any(|command| matches!(command, Command::Cancel { .. } | Command::Shutdown))
    }

    /// Takes the worktree activations that arrived between a tool result and
    /// the next request, keeping the other commands in order.
    pub(super) fn collect_activations(&mut self) {
        while let Ok(command) = self.commands.try_recv() {
            self.inbox.push_back(command);
        }
        let mut remaining = VecDeque::new();
        while let Some(command) = self.inbox.pop_front() {
            match command {
                Command::ActivateWorktree { base } => self.activation.push_back(base),
                other => remaining.push_back(other),
            }
        }
        self.inbox = remaining;
    }
}

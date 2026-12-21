//! The client-side fan-out table: which pane's channels receive a given
//! terminal session's traffic, with the connection's sticky failure and
//! the command taps that carry a session across a reconnection.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crossbeam_channel::Sender;
use horizon_terminal_core::{TerminalCommand, TerminalUpdate};
use uuid::Uuid;

/// Identifies one local attachment, including replacements of the same session.
/// This identity never crosses the wire: late events and handle cleanup must
/// only affect the channels registered by their own attachment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct RouteKey<I> {
    session_id: I,
    generation: Uuid,
}

impl<I: Copy> RouteKey<I> {
    fn new(session_id: I) -> Self {
        Self {
            session_id,
            generation: Uuid::new_v4(),
        }
    }

    pub(super) fn session_id(self) -> I {
        self.session_id
    }
}

pub(super) struct TerminalRoutes {
    state: Mutex<TerminalRouteState>,
}

struct TerminalRouteState {
    terminals: HashMap<Uuid, TerminalRoute>,
    failure: Option<String>,
}

/// The three channels of one attachment retire together. A connection
/// failure closes only commands, keeping the pane's diagnostic channels.
/// What is told that an event has arrived.
pub(super) type Heard = Arc<dyn Fn() + Send + Sync>;

struct TerminalRoute {
    key: RouteKey<Uuid>,
    /// The pane-facing events: the state and the bytes after it, and
    /// title/bell/clipboard/exit/error.
    events: Sender<TerminalUpdate>,
    /// Told when an event has been put on `events`: whoever takes them
    /// from there is not waiting on it.
    heard: Option<Heard>,
    /// The pane→runtime leg of this attachment's command path, shared with
    /// the forwarding thread the handle's registration spawned — see
    /// [`CommandTap`].
    commands: Option<Arc<CommandTap>>,
    /// Whether an attachment has been wired for this route. A route the
    /// shell registered but never attached waits for its own create or
    /// attach call; a reconnecting runtime re-attaches only the routes
    /// that were live before the connection dropped.
    attached: bool,
}

/// The pane→runtime leg of one attachment's command path. The pane's
/// crossbeam channel feeds a forwarding thread, which hands each command
/// to whichever attachment holds the receiving half. The tap keeps that
/// receiving half until an attachment takes it — so a command sent right
/// after the pane is made waits for the attachment instead of going
/// nowhere — and a second take replaces the receiver a previous
/// attachment still held with a fresh channel.
pub(super) struct CommandTap {
    inner: Mutex<CommandTapInner>,
}

struct CommandTapInner {
    sender: tokio::sync::mpsc::UnboundedSender<TerminalCommand>,
    /// The current channel's receiving half, until an attachment takes it.
    receiver: Option<tokio::sync::mpsc::UnboundedReceiver<TerminalCommand>>,
}

impl CommandTap {
    /// A tap, armed with a channel whose receiving half waits for the
    /// first attachment.
    pub(super) fn new() -> Arc<Self> {
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        Arc::new(Self {
            inner: Mutex::new(CommandTapInner {
                sender,
                receiver: Some(receiver),
            }),
        })
    }

    /// The receiving half for the next attachment: the one the tap has
    /// held since it was made, so commands sent before the attachment was
    /// wired arrive with it, or a fresh one replacing the receiver a
    /// previous attachment still holds (whose command leg ends as the old
    /// sender drops).
    pub(super) fn take(&self) -> tokio::sync::mpsc::UnboundedReceiver<TerminalCommand> {
        let mut inner = self.inner.lock().unwrap();
        if inner.receiver.is_none() {
            let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
            inner.sender = sender;
            inner.receiver = Some(receiver);
        }
        inner
            .receiver
            .take()
            .expect("the tap just armed a receiver")
    }

    /// Hands `command` to the attachment that currently holds the
    /// receiving half; `false` when there is none.
    pub(super) fn send(&self, command: TerminalCommand) -> bool {
        self.inner.lock().unwrap().sender.send(command).is_ok()
    }
}

impl TerminalRoutes {
    pub(super) fn new() -> Self {
        Self {
            state: Mutex::new(TerminalRouteState {
                terminals: HashMap::new(),
                failure: None,
            }),
        }
    }

    pub(super) fn register_terminal(
        &self,
        session_id: Uuid,
        events: Sender<TerminalUpdate>,
        tap: Arc<CommandTap>,
    ) -> RouteKey<Uuid> {
        let key = RouteKey::new(session_id);
        let mut state = self.state.lock().unwrap();
        if let Some(message) = state.failure.clone() {
            // A dead runtime surfaces as an error event.
            let _ = events.send(TerminalUpdate::Error(message));
            return key;
        }
        state.terminals.insert(
            session_id,
            TerminalRoute {
                key,
                events,
                heard: None,
                commands: Some(tap),
                attached: false,
            },
        );
        key
    }

    /// A fresh command receiver for `key`'s next attachment — the leg the
    /// runtime wires `run_terminal_attachment` on. `None` when no route
    /// is registered for it anymore (its pane left while the call was in
    /// flight) or its command leg was closed for good.
    pub(super) fn retake(
        &self,
        key: RouteKey<Uuid>,
    ) -> Option<tokio::sync::mpsc::UnboundedReceiver<TerminalCommand>> {
        let state = self.state.lock().unwrap();
        let route = (state.terminals.get(&key.session_id)).filter(|route| route.key == key)?;
        Some(route.commands.as_ref()?.take())
    }

    /// Marks `key`'s route as holding a live attachment.
    pub(super) fn mark_attached(&self, key: RouteKey<Uuid>) {
        let mut state = self.state.lock().unwrap();
        if let Some(route) =
            (state.terminals.get_mut(&key.session_id)).filter(|route| route.key == key)
        {
            route.attached = true;
        }
    }

    /// Every route that held a live attachment before the connection
    /// dropped — the set a reconnecting runtime re-attaches.
    pub(super) fn attached_routes(&self) -> Vec<RouteKey<Uuid>> {
        let state = self.state.lock().unwrap();
        (state.terminals.values())
            .filter(|route| route.attached)
            .map(|route| route.key)
            .collect()
    }

    /// Has `heard` told of every event routed to the attachment from now
    /// on.
    pub(super) fn hear_terminal_events(&self, key: RouteKey<Uuid>, heard: Heard) {
        let mut state = self.state.lock().unwrap();
        if let Some(route) =
            (state.terminals.get_mut(&key.session_id)).filter(|route| route.key == key)
        {
            route.heard = Some(heard);
        }
    }

    pub(super) fn unregister_terminal(&self, key: RouteKey<Uuid>) {
        let mut state = self.state.lock().unwrap();
        if state
            .terminals
            .get(&key.session_id)
            .is_some_and(|route| route.key == key)
        {
            state.terminals.remove(&key.session_id);
        }
    }

    /// Injects `command` into every registered terminal's command tap —
    /// the broadcast target for a live theme apply's color-scheme re-push
    /// (`TerminaldHandle::broadcast_terminal_color_scheme`). Fire-and-forget,
    /// same as every per-session command send.
    pub(super) fn broadcast_terminal_command(&self, command: TerminalCommand) {
        let state = self.state.lock().unwrap();
        for route in state.terminals.values() {
            if let Some(tap) = &route.commands {
                let _ = tap.send(command.clone());
            }
        }
    }

    /// One incoming non-frame event from a terminal attachment's `events`
    /// channel, routed to its pane. `Exited` also retires the route,
    /// exactly as the JSONL dispatch did.
    pub(super) fn route_terminal_update(&self, key: RouteKey<Uuid>, update: TerminalUpdate) {
        let exited = matches!(update, TerminalUpdate::Exited);
        let mut state = self.state.lock().unwrap();
        let route = (state.terminals.get(&key.session_id)).filter(|route| route.key == key);
        let Some(route) = route else {
            return;
        };
        let heard = route.heard.clone();
        if route.events.send(update).is_err() || exited {
            state.terminals.remove(&key.session_id);
        }
        // (Told with the routes free: what it wakes may come back here.)
        drop(state);
        if let Some(heard) = heard {
            heard();
        }
    }

    /// A terminal-scoped failure that concerns only one session — e.g. a
    /// `create_terminal` call's spawn error, which the JSONL wire used to
    /// deliver as a `TerminalUpdate::Error` on the update stream.
    pub(super) fn terminal_failed(&self, key: RouteKey<Uuid>, message: String) {
        self.route_terminal_update(key, TerminalUpdate::Error(message));
    }

    /// The terminal runtime is gone and is not coming back: every
    /// registered terminal pane hears about it on its event stream, and
    /// later registrations inherit the sticky failure.
    pub(super) fn connection_failed(&self, message: String) {
        let terminal_routes = {
            let mut state = self.state.lock().unwrap();
            state.failure = Some(message.clone());
            state
                .terminals
                .values_mut()
                .map(|route| {
                    route.commands = None;
                    route.events.clone()
                })
                .collect::<Vec<_>>()
        };
        for sender in terminal_routes {
            let _ = sender.send(TerminalUpdate::Error(message.clone()));
        }
    }

    /// The connection under established terminals dropped and the runtime
    /// is reconnecting: every pane hears what happened. The routes stay
    /// registered and no failure is remembered — a pane opened meanwhile
    /// queues its own create or attach for the next connection, and the
    /// command it sent right away waits in its tap for the attachment.
    pub(super) fn connection_lost(&self, message: String) {
        let terminal_routes = {
            let state = self.state.lock().unwrap();
            (state.terminals.values())
                .map(|route| route.events.clone())
                .collect::<Vec<_>>()
        };
        for sender in terminal_routes {
            let _ = sender.send(TerminalUpdate::Error(message.clone()));
        }
    }
}

#[cfg(test)]
mod tests;

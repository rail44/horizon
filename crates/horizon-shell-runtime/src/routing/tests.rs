use super::*;

struct Peer {
    id: RouteKey<Uuid>,
    events: crossbeam_channel::Receiver<TerminalUpdate>,
    commands: tokio::sync::mpsc::UnboundedReceiver<TerminalCommand>,
}

fn register(routes: &TerminalRoutes) -> Peer {
    let id = Uuid::new_v4();
    let (event_tx, events) = crossbeam_channel::unbounded();
    let (command_tx, commands) = tokio::sync::mpsc::unbounded_channel();
    let id = routes.register_terminal(id, event_tx, command_tx);
    Peer {
        id,
        events,
        commands,
    }
}

#[test]
fn exit_retires_all_channels_after_delivering_the_exit() {
    let routes = TerminalRoutes::new();
    let peer = register(&routes);
    routes.route_terminal_update(peer.id, TerminalUpdate::Exited);
    std::assert_matches!(peer.events.try_recv().unwrap(), TerminalUpdate::Exited);
    std::assert_matches!(
        peer.events.try_recv(),
        Err(crossbeam_channel::TryRecvError::Disconnected)
    );
    assert!(peer.commands.is_closed());
}

#[test]
fn a_closed_event_consumer_retires_the_whole_route() {
    let routes = TerminalRoutes::new();
    let peer = register(&routes);
    drop(peer.events);
    routes.route_terminal_update(peer.id, TerminalUpdate::Error("closed".into()));
    assert!(peer.commands.is_closed());
}

#[test]
fn connection_failure_keeps_diagnostics_and_closes_commands() {
    let routes = TerminalRoutes::new();
    let peer = register(&routes);
    routes.connection_failed("runtime gone".into());
    std::assert_matches!(
        peer.events.try_recv().unwrap(), TerminalUpdate::Error(message) if message == "runtime gone"
    );
    assert!(peer.commands.is_closed());
    routes.terminal_failed(peer.id, "later diagnostic".into());
    std::assert_matches!(
        peer.events.try_recv().unwrap(), TerminalUpdate::Error(message) if message == "later diagnostic"
    );

    let later = register(&routes);
    std::assert_matches!(
        later.events.try_recv().unwrap(), TerminalUpdate::Error(message) if message == "runtime gone"
    );
    // (Never registered: nothing more comes.)
    std::assert_matches!(
        later.events.try_recv(),
        Err(crossbeam_channel::TryRecvError::Disconnected)
    );
    assert!(later.commands.is_closed());
    routes.unregister_terminal(peer.id);
    std::assert_matches!(
        peer.events.try_recv(),
        Err(crossbeam_channel::TryRecvError::Disconnected)
    );
}

#[test]
fn stale_terminal_updates_and_cleanup_leave_the_replacement_live() {
    let routes = TerminalRoutes::new();
    let old = register(&routes);
    let (events_tx, events) = crossbeam_channel::unbounded();
    let (commands_tx, commands) = tokio::sync::mpsc::unbounded_channel();
    routes.register_terminal(old.id.session_id(), events_tx, commands_tx);
    routes.route_terminal_update(old.id, TerminalUpdate::Bell);
    routes.terminal_failed(old.id, "stale failure".into());
    routes.route_terminal_update(old.id, TerminalUpdate::Exited);
    routes.unregister_terminal(old.id);
    assert!(events.try_recv().is_err());
    assert!(!commands.is_closed());
}

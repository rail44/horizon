use super::*;

struct Peer {
    id: RouteKey<Uuid>,
    events: crossbeam_channel::Receiver<TerminalUpdate>,
    commands: tokio::sync::mpsc::UnboundedReceiver<TerminalCommand>,
}

fn register(routes: &TerminalRoutes) -> Peer {
    let id = Uuid::new_v4();
    let (event_tx, events) = crossbeam_channel::unbounded();
    let id = routes.register_terminal(id, event_tx, CommandTap::new());
    let commands = routes.retake(id).unwrap_or_else(|| {
        // A route the sticky failure refused: a receiver with no sender.
        let (_sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        receiver
    });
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
    let replacement = routes.register_terminal(old.id.session_id(), events_tx, CommandTap::new());
    let commands = routes
        .retake(replacement)
        .expect("the replacement's command tap");
    routes.route_terminal_update(old.id, TerminalUpdate::Bell);
    routes.terminal_failed(old.id, "stale failure".into());
    routes.route_terminal_update(old.id, TerminalUpdate::Exited);
    routes.unregister_terminal(old.id);
    assert!(events.try_recv().is_err());
    assert!(!commands.is_closed());
}

#[test]
fn a_command_tap_holds_its_receiver_until_an_attachment_takes_it() {
    let tap = CommandTap::new();
    // A command sent right after the pane is made waits for the attachment.
    assert!(tap.send(TerminalCommand::WantState));
    let mut first = tap.take();
    std::assert_matches!(first.try_recv(), Ok(TerminalCommand::WantState));

    // Taking again replaces the receiver the previous attachment held.
    let mut second = tap.take();
    assert!(first.try_recv().is_err(), "the replaced receiver is closed");
    assert!(tap.send(TerminalCommand::Shutdown));
    std::assert_matches!(second.try_recv(), Ok(TerminalCommand::Shutdown));

    // With no attachment holding the receiver, commands go nowhere.
    drop(second);
    assert!(
        !tap.send(TerminalCommand::WantState),
        "commands without an attachment are dropped"
    );
    // And the next attachment gets a fresh channel.
    let mut third = tap.take();
    assert!(tap.send(TerminalCommand::WantState));
    std::assert_matches!(third.try_recv(), Ok(TerminalCommand::WantState));
}

#[test]
fn a_lost_connection_keeps_the_routes_for_the_reattach() {
    let routes = TerminalRoutes::new();
    let attached = register(&routes);
    let pending = register(&routes);
    routes.mark_attached(attached.id);

    routes.connection_lost("connection lost".into());
    for peer in [&attached, &pending] {
        std::assert_matches!(
            peer.events.try_recv().unwrap(),
            TerminalUpdate::Error(message) if message == "connection lost"
        );
    }

    // Only the route that held a live attachment is re-attached on the
    // next connection; the one still waiting for its own create is not.
    std::assert_matches!(routes.attached_routes().as_slice(), [attached_route]
        if *attached_route == attached.id);
    routes.mark_attached(pending.id);
    assert_eq!(routes.attached_routes().len(), 2);

    // A pane opened meanwhile registers cleanly: no failure is inherited.
    let later = register(&routes);
    std::assert_matches!(later.events.try_recv(), Err(_));

    // Both taps still carry a fresh receiver for the next attachment.
    assert!(routes.retake(attached.id).is_some());
    assert!(routes.retake(pending.id).is_some());
}

//! Client-runtime tests against in-process fake `horizon-terminald` hubs,
//! each served over the transport production uses: a fake remoc
//! `TerminalHub` here (`Connect::io` + the rtc `*ServerShared`, Postbag
//! codec). Each fake records every call, so tests drive updates and
//! observe commands.
//!
//! Adoption condition 3 note: the client half of every stream here is polled
//! by the runtime's own dedicated thread (`spawn`/`spawn_test_stream`), so
//! serving the fake daemon from the test's runtime is already "both ends
//! concurrently". The tests use a multi-thread flavor because the fake
//! daemons' mux/serve tasks live on the test's own runtime, and the test
//! bodies block it (crossbeam `recv_timeout`, thread joins) exactly like the
//! production sync world does -- on a current-thread runtime that would
//! freeze the daemon.
//!
//! Socket-based cases use `connection`'s connect-only test implementation.
//! A listener gap during simulated recovery must not start a real daemon;
//! process spawning is covered separately by the daemon e2e suite.

mod spawn_isolation;

use std::collections::HashMap;
use std::sync::Mutex as StdMutex;
use std::time::{Duration, Instant};

use horizon_terminal_core::wire::{
    HandOverRefused, TERMINAL_PROTOCOL_VERSION, TerminalAttachment, TerminalHub, TerminalHubClient,
    TerminalHubHello, TerminalHubServerShared,
};
use horizon_terminal_core::{ClipboardDestination, TerminalColorScheme, TerminalSize};
use horizon_wire::{ClientHello, HubError, VersionRange, WireCodec};
use remoc::rch;
use remoc::rtc::{Client as _, ServerShared as _};
use tokio::task::JoinHandle;

use super::*;

fn spec() -> TerminalSpawnSpec {
    TerminalSpawnSpec {
        shell: "/bin/sh".into(),
        args: Vec::new(),
        term: "xterm-256color".into(),
        scrollback_lines: 1_000,
        color_scheme: TerminalColorScheme::default(),
        control_socket: "/tmp/horizon-control.sock".into(),
        fallback_cwd: "/tmp".into(),
        spawn_source_session_id: None,
        initial_size: TerminalSize::new(80, 24),
    }
}

/// The peer halves of a terminal attachment the fake hub handed out: the
/// test publishes frames on the `frames` watch, sends non-frame events on
/// `events`, and reads commands through `commands`.
struct TerminalPeer {
    events: rch::mpsc::Sender<TerminalUpdate, WireCodec>,
    commands: rch::mpsc::Receiver<TerminalCommand, WireCodec>,
}

/// One recorded terminal-hub call, with whatever live halves the fake
/// daemon kept.
enum TerminalCall {
    Hello,
    CreateTerminal {
        session_id: Uuid,
        // Both boxed for `clippy::large_enum_variant`: `TerminalPeer`
        // carries a watch sender, and `TerminalSpawnSpec` is a wide struct
        // -- together they dwarf every other recorded call.
        spec: Box<TerminalSpawnSpec>,
        peer: Box<TerminalPeer>,
    },
    AttachTerminal {
        session_id: Uuid,
        /// `None` when the fake reported `TerminalNotFound`.
        peer: Option<Box<TerminalPeer>>,
    },
    ListTerminals,
    Drain,
    HandOver,
}

impl std::fmt::Debug for TerminalCall {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            TerminalCall::Hello => "Hello",
            TerminalCall::CreateTerminal { .. } => "CreateTerminal",
            TerminalCall::AttachTerminal { .. } => "AttachTerminal",
            TerminalCall::ListTerminals => "ListTerminals",
            TerminalCall::Drain => "Drain",
            TerminalCall::HandOver => "HandOver",
        };
        f.write_str(name)
    }
}

/// Scripted behavior shared by both fake hubs.
#[derive(Default)]
struct FakeBehavior {
    /// Reject `hello` with a version-range error.
    reject_hello: bool,
    /// Never answer `hello` (the call blocks forever) — for the
    /// drop-during-hello test, which aborts the daemon while the call is
    /// in flight.
    hang_hello: bool,
    /// Answer `hello` normally but fail every later call — the terminald
    /// skew insurance's trigger (`docs/terminald-split-design.md` decision
    /// 6): a peer that negotiates fine and then cannot actually be talked
    /// to.
    fail_after_hello: bool,
    /// Ids `attach_terminal` reports `TerminalNotFound` for.
    missing_terminals: Vec<Uuid>,
    /// Successive `list_terminals` replies, popped front-first; empty →
    /// reply with an empty list.
    terminal_lists: Vec<Vec<TerminalSummary>>,
}

struct FakeTerminalHub {
    behavior: StdMutex<FakeBehavior>,
    calls: tokio::sync::mpsc::UnboundedSender<TerminalCall>,
}

impl FakeTerminalHub {
    fn terminal_attachment(&self) -> (TerminalAttachment, TerminalPeer) {
        let (event_tx, event_rx) = rch::mpsc::with_local_buffer::<TerminalUpdate, WireCodec>(16);
        let event_rx =
            event_rx.set_max_item_size::<{ horizon_wire::TERMINAL_EVENT_MAX_ITEM_BYTES }>();
        let (command_tx, command_rx) =
            rch::mpsc::with_local_buffer::<TerminalCommand, WireCodec>(16);
        (
            TerminalAttachment {
                events: event_rx,
                commands: command_tx,
            },
            TerminalPeer {
                events: event_tx,
                commands: command_rx,
            },
        )
    }
}

fn rejected_hello() -> HubError {
    HubError::IncompatibleVersion {
        client: VersionRange {
            min_supported: TERMINAL_PROTOCOL_VERSION,
            current: TERMINAL_PROTOCOL_VERSION,
        },
        daemon: VersionRange {
            min_supported: TERMINAL_PROTOCOL_VERSION + 5,
            current: TERMINAL_PROTOCOL_VERSION + 5,
        },
    }
}

impl TerminalHub for FakeTerminalHub {
    async fn hello(&self, _client: ClientHello) -> Result<TerminalHubHello, HubError> {
        if self.behavior.lock().unwrap().hang_hello {
            std::future::pending::<()>().await;
        }
        if self.behavior.lock().unwrap().reject_hello {
            return Err(rejected_hello());
        }
        let _ = self.calls.send(TerminalCall::Hello);
        Ok(TerminalHubHello {
            negotiated: TERMINAL_PROTOCOL_VERSION,
            binary_id: "fake-terminald".to_string(),
            hands_over: true,
        })
    }

    async fn list_terminals(&self) -> Result<Vec<TerminalSummary>, HubError> {
        let _ = self.calls.send(TerminalCall::ListTerminals);
        let mut behavior = self.behavior.lock().unwrap();
        if behavior.fail_after_hello {
            return Err(HubError::Call("simulated failure after hello".into()));
        }
        if behavior.terminal_lists.is_empty() {
            Ok(Vec::new())
        } else {
            Ok(behavior.terminal_lists.remove(0))
        }
    }

    async fn create_terminal(
        &self,
        session_id: Uuid,
        spec: TerminalSpawnSpec,
    ) -> Result<TerminalAttachment, HubError> {
        let (attachment, peer) = self.terminal_attachment();
        let _ = self.calls.send(TerminalCall::CreateTerminal {
            session_id,
            spec: Box::new(spec),
            peer: Box::new(peer),
        });
        Ok(attachment)
    }

    async fn attach_terminal(&self, session_id: Uuid) -> Result<TerminalAttachment, HubError> {
        if self
            .behavior
            .lock()
            .unwrap()
            .missing_terminals
            .contains(&session_id)
        {
            let _ = self.calls.send(TerminalCall::AttachTerminal {
                session_id,
                peer: None,
            });
            return Err(HubError::TerminalNotFound);
        }
        let (attachment, peer) = self.terminal_attachment();
        let _ = self.calls.send(TerminalCall::AttachTerminal {
            session_id,
            peer: Some(Box::new(peer)),
        });
        Ok(attachment)
    }

    async fn drain(&self) -> Result<(), HubError> {
        let _ = self.calls.send(TerminalCall::Drain);
        Ok(())
    }

    async fn hand_over(&self) -> Result<HandOverRefused, HubError> {
        let _ = self.calls.send(TerminalCall::HandOver);
        Ok(HandOverRefused {
            reason: "a fake hub has no next image".into(),
        })
    }
}

/// Serves a [`FakeTerminalHub`] over `stream`. Returns the recorded-call
/// receiver plus the serve/mux task handles (abort them to simulate the
/// daemon dying).
async fn serve_fake_terminal_hub<S>(
    stream: S,
    behavior: FakeBehavior,
) -> (
    tokio::sync::mpsc::UnboundedReceiver<TerminalCall>,
    JoinHandle<()>,
    JoinHandle<()>,
)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Sync + Unpin + 'static,
{
    let (read_half, write_half) = tokio::io::split(stream);
    let (conn, mut base_tx, _base_rx) =
        remoc::Connect::io::<_, _, TerminalHubClient<WireCodec>, (), WireCodec>(
            remoc::Cfg::default(),
            read_half,
            write_half,
        )
        .await
        .expect("fake terminald remoc connect");
    let conn_task = tokio::spawn(async move {
        let _ = conn.await;
    });
    let conn_abort = conn_task.abort_handle();
    let (calls_tx, calls_rx) = tokio::sync::mpsc::unbounded_channel();
    let hub = FakeTerminalHub {
        behavior: StdMutex::new(behavior),
        calls: calls_tx,
    };
    let (server, mut client) =
        TerminalHubServerShared::<_, WireCodec>::with_request_buffer(std::sync::Arc::new(hub), 8);
    // Mirror the real daemon's pre-transport rtc caps (main.rs) so the
    // boundary tests exercise the same enforcement.
    client.set_max_request_size(horizon_wire::RTC_MAX_REQUEST_BYTES);
    client.set_max_response_size(horizon_wire::RTC_MAX_REPLY_BYTES);
    base_tx
        .send(client)
        .await
        .expect("hand the hub client to the runtime");
    let serve_task = tokio::spawn(async move {
        let _ = server.serve().await;
        // The real daemon aborts its mux once the serve loop ends
        // (`serve_connection_halves`); a fake that keeps the socket open
        // would hide the disconnect from the client under test.
        conn_abort.abort();
    });
    (calls_rx, conn_task, serve_task)
}

async fn next_terminal_call(
    calls: &mut tokio::sync::mpsc::UnboundedReceiver<TerminalCall>,
) -> TerminalCall {
    tokio::time::timeout(Duration::from_secs(5), calls.recv())
        .await
        .expect("timed out waiting for a terminal hub call")
        .expect("fake terminald stopped recording calls")
}

/// The runtime probes `list_terminals` right after `hello`
/// (`terminal::establish`'s skew insurance), so every terminald test sees
/// those two calls before its own.
async fn expect_terminald_handshake(
    calls: &mut tokio::sync::mpsc::UnboundedReceiver<TerminalCall>,
) {
    std::assert_matches!(next_terminal_call(calls).await, TerminalCall::Hello);
    std::assert_matches!(next_terminal_call(calls).await, TerminalCall::ListTerminals);
}

/// Reads a terminal handle's events until `Output(bytes)` arrives, the
/// others passed by.
async fn recv_output(events: crossbeam_channel::Receiver<TerminalUpdate>, bytes: &[u8]) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match events.try_recv() {
            Ok(TerminalUpdate::Output(got)) if got == bytes => return,
            Ok(_) => {}
            Err(_) => {
                assert!(Instant::now() < deadline, "no output {bytes:?}");
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
    }
}

/// A start returns before the connection is up, and a terminal created
/// before the handshake completes is dispatched once it does.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn start_returns_before_the_connection_and_a_queued_create_arrives_after() {
    let (client, server) = tokio::io::duplex(64 * 1024);
    // The daemon is served only after this returns: a start that waited
    // for the connection would not return at all.
    let handle = TerminaldHandle::start_on_stream(client);

    // Queued before the daemon has even completed a handshake.
    let terminal_id = Uuid::new_v4();
    let terminal = handle.start_terminal(terminal_id, spec());

    let (mut calls, _conn, _serve) = serve_fake_terminal_hub(server, FakeBehavior::default()).await;
    expect_terminald_handshake(&mut calls).await;
    let TerminalCall::CreateTerminal {
        session_id,
        spec: received_spec,
        peer,
    } = next_terminal_call(&mut calls).await
    else {
        panic!("expected the queued create to arrive first after the handshake");
    };
    assert_eq!(session_id, terminal_id);
    assert_eq!(*received_spec, spec());

    let output = TerminalUpdate::Output(b"ready".to_vec());
    peer.events.send(output).await.unwrap();
    recv_output(terminal.events(), b"ready").await;
}

/// The JSONL wire needed a `request_id` correlation map to keep two
/// in-flight terminal lists apart; rtc calls return futures, so the reply
/// routing is structural now. Two concurrent lists must still each get
/// their own answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_terminal_lists_each_get_their_own_reply() {
    let (client, server) = tokio::io::duplex(64 * 1024);
    let handle = TerminaldHandle::start_on_stream(client);

    let first_session = Uuid::new_v4();
    let second_session = Uuid::new_v4();
    let behavior = FakeBehavior {
        terminal_lists: vec![
            // The first reply is consumed by the establish-time skew probe.
            Vec::new(),
            vec![TerminalSummary {
                session_id: first_session,
            }],
            vec![TerminalSummary {
                session_id: second_session,
            }],
        ],
        ..FakeBehavior::default()
    };
    let (_calls, _conn, _serve) = serve_fake_terminal_hub(server, behavior).await;

    let first_handle = handle.clone();
    let first = std::thread::spawn(move || first_handle.terminal_list().unwrap());
    let second_handle = handle.clone();
    let second = std::thread::spawn(move || second_handle.terminal_list().unwrap());

    let mut returned = vec![
        first.join().unwrap()[0].session_id,
        second.join().unwrap()[0].session_id,
    ];
    returned.sort_unstable();
    let mut expected = vec![first_session, second_session];
    expected.sort_unstable();
    assert_eq!(returned, expected);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn terminal_batch_attach_keeps_attached_sessions_and_drops_not_found() {
    let (client, server) = tokio::io::duplex(64 * 1024);
    let handle = TerminaldHandle::start_on_stream(client);
    let attached_id = Uuid::new_v4();
    let missing_id = Uuid::new_v4();

    let behavior = FakeBehavior {
        missing_terminals: vec![missing_id],
        ..FakeBehavior::default()
    };
    let (mut calls, _conn, _serve) = serve_fake_terminal_hub(server, behavior).await;

    let attach_handle = handle.clone();
    let attached =
        std::thread::spawn(move || attach_handle.attach_terminals(vec![attached_id, missing_id]));

    expect_terminald_handshake(&mut calls).await;
    let mut peers = HashMap::new();
    for _ in 0..2 {
        let TerminalCall::AttachTerminal { session_id, peer } =
            next_terminal_call(&mut calls).await
        else {
            panic!("expected an attach call");
        };
        peers.insert(session_id, peer);
    }
    assert!(peers[&missing_id].is_none());
    let peer = peers
        .remove(&attached_id)
        .flatten()
        .expect("the attached session should have live channels");

    let output = TerminalUpdate::Output(b"survived".to_vec());
    peer.events.send(output).await.unwrap();

    let mut sessions = attached.join().unwrap();
    assert_eq!(sessions.len(), 1);
    let (session_id, session) = sessions.pop().unwrap();
    assert_eq!(session_id, attached_id);
    recv_output(session.events(), b"survived").await;
}

/// Review fix 5: a `Clipboard` event larger than the old 1 MiB events cap
/// (an OSC 52 copy of a big selection) must reach the pane — v10 carried it
/// on the 4 MiB `updates` mpsc, and the events cap must not silently shrink
/// that to a quarter.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_large_clipboard_event_reaches_the_pane() {
    let big_text = "C".repeat(2 * 1024 * 1024);
    let (client, server) = tokio::io::duplex(64 * 1024);
    let handle = TerminaldHandle::start_on_stream(client);
    let terminal = handle.start_terminal(Uuid::new_v4(), spec());

    let (mut calls, _conn, _serve) = serve_fake_terminal_hub(server, FakeBehavior::default()).await;
    expect_terminald_handshake(&mut calls).await;
    let TerminalCall::CreateTerminal { peer, .. } = next_terminal_call(&mut calls).await else {
        panic!("expected a create call");
    };
    let peer = *peer;

    peer.events
        .send(TerminalUpdate::Clipboard {
            text: big_text.clone(),
            destination: ClipboardDestination::Clipboard,
        })
        .await
        .expect("the fake daemon should accept a large clipboard send");

    let update = terminal
        .events()
        .recv_timeout(Duration::from_secs(5))
        .expect("a >1 MiB clipboard event must reach the pane");
    match update {
        TerminalUpdate::Clipboard { text, destination } => {
            assert_eq!(text.len(), big_text.len());
            assert_eq!(destination, ClipboardDestination::Clipboard);
        }
        other => panic!("expected a Clipboard event, got {other:?}"),
    }
}

/// The terminal runtime gets the same guarantee: dropping it (a window
/// closing, a handle going out of scope) must never kill the PTYs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn dropping_the_terminal_runtime_does_not_send_drain() {
    let (client, server) = tokio::io::duplex(4096);
    let handle = TerminaldHandle::start_on_stream(client);
    let (mut calls, _conn, serve) = serve_fake_terminal_hub(server, FakeBehavior::default()).await;
    expect_terminald_handshake(&mut calls).await;

    drop(handle);

    tokio::time::timeout(Duration::from_secs(5), serve)
        .await
        .expect("the fake daemon's serve loop should end after the runtime drops")
        .unwrap();
    let mut saw = Vec::new();
    while let Ok(call) = calls.try_recv() {
        saw.push(call);
    }
    assert!(
        !saw.iter().any(|call| matches!(call, TerminalCall::Drain)),
        "dropping the terminal runtime must not drain the daemon: {saw:?}"
    );
}

/// An established connection that ends reaches its panes with the chmux
/// task's own report of why it ended, not just a bare disconnect.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_established_disconnect_tells_the_panes_why() {
    let (client, server) = tokio::io::duplex(64 * 1024);
    let handle = TerminaldHandle::start_on_stream(client);
    let terminal = handle.start_terminal(Uuid::new_v4(), spec());

    let (mut calls, conn, _serve) = serve_fake_terminal_hub(server, FakeBehavior::default()).await;
    expect_terminald_handshake(&mut calls).await;
    let TerminalCall::CreateTerminal { peer, .. } = next_terminal_call(&mut calls).await else {
        panic!("expected the terminal's create");
    };
    peer.events
        .send(TerminalUpdate::Output(b"ready".to_vec()))
        .await
        .unwrap();
    recv_output(terminal.events(), b"ready").await;

    conn.abort();

    let terminal_error = terminal
        .events()
        .recv_timeout(Duration::from_secs(5))
        .unwrap();
    let TerminalUpdate::Error(message) = terminal_error else {
        panic!("expected the disconnect to reach the pane, got {terminal_error:?}");
    };
    assert!(
        message.starts_with("established terminald disconnected"),
        "the disconnect message was: {message}"
    );
    assert!(
        message.contains("end of receive stream"),
        "the message must carry the mux task's reason; it was: {message}"
    );
}

/// A connection that ends after establishment is made again, and the
/// session it carried is attached to the daemon on the new one: the pane
/// stays where it was, asks for the terminal's state again, and its
/// output and input flow over the new attachment.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_established_disconnect_is_reconnected_and_the_sessions_reattached() {
    let (socket_path, control_socket) = stub_socket_paths("trec");
    let listener = bind_stub_listener(&socket_path);
    let handle = TerminaldHandle::start(&socket_path, &control_socket);

    let (stream, _) = listener.accept().await.unwrap();
    let (mut calls, conn, _serve) = serve_fake_terminal_hub(stream, FakeBehavior::default()).await;
    expect_terminald_handshake(&mut calls).await;

    let id = Uuid::new_v4();
    let terminal = handle.start_terminal(id, spec());
    let TerminalCall::CreateTerminal {
        session_id,
        peer: before,
        ..
    } = next_terminal_call(&mut calls).await
    else {
        panic!("expected the terminal's create");
    };
    assert_eq!(session_id, id);
    before
        .events
        .send(TerminalUpdate::Output(b"before".to_vec()))
        .await
        .unwrap();
    recv_output(terminal.events(), b"before").await;

    // The connection goes away with the session still running.
    conn.abort();
    let lost = terminal
        .events()
        .recv_timeout(Duration::from_secs(5))
        .unwrap();
    std::assert_matches!(lost, TerminalUpdate::Error(message)
        if message.starts_with("established terminald disconnected"));

    let (stream, _) = listener.accept().await.unwrap();
    let (mut calls_again, _conn_again, _serve_again) =
        serve_fake_terminal_hub(stream, FakeBehavior::default()).await;
    expect_terminald_handshake(&mut calls_again).await;
    let TerminalCall::AttachTerminal {
        session_id,
        peer: Some(mut again),
    } = next_terminal_call(&mut calls_again).await
    else {
        panic!("expected the session to be attached again");
    };
    assert_eq!(session_id, id);

    // The pane kept its view, so the runtime asks for the state the
    // daemon holds now.
    let asked = tokio::time::timeout(Duration::from_secs(5), again.commands.recv())
        .await
        .expect("timed out waiting for the resync command")
        .unwrap()
        .expect("a command on the new attachment");
    std::assert_matches!(asked, TerminalCommand::WantState);

    again
        .events
        .send(TerminalUpdate::Output(b"after".to_vec()))
        .await
        .unwrap();
    recv_output(terminal.events(), b"after").await;

    let input = TerminalCommand::Input(b"typed".to_vec());
    terminal.sender().send(input.clone()).unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), again.commands.recv())
            .await
            .unwrap()
            .unwrap(),
        Some(input)
    );

    drop(handle);
    let _ = std::fs::remove_file(&socket_path);
}

/// A session the daemon no longer has when the connection comes back is
/// reported to its pane as ended, so the workspace closes it like any
/// other session that ended.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_session_gone_from_the_daemon_reports_exited_on_the_reattach() {
    let (socket_path, control_socket) = stub_socket_paths("tgone");
    let listener = bind_stub_listener(&socket_path);
    let handle = TerminaldHandle::start(&socket_path, &control_socket);

    let (stream, _) = listener.accept().await.unwrap();
    let (mut calls, conn, _serve) = serve_fake_terminal_hub(stream, FakeBehavior::default()).await;
    expect_terminald_handshake(&mut calls).await;

    let id = Uuid::new_v4();
    let terminal = handle.start_terminal(id, spec());
    let TerminalCall::CreateTerminal { peer, .. } = next_terminal_call(&mut calls).await else {
        panic!("expected the terminal's create");
    };
    peer.events
        .send(TerminalUpdate::Output(b"ready".to_vec()))
        .await
        .unwrap();
    recv_output(terminal.events(), b"ready").await;

    conn.abort();
    std::assert_matches!(
        terminal
            .events()
            .recv_timeout(Duration::from_secs(5))
            .unwrap(),
        TerminalUpdate::Error(_)
    );

    // The daemon the runtime comes back to no longer has the session.
    let behavior = FakeBehavior {
        missing_terminals: vec![id],
        ..FakeBehavior::default()
    };
    let (stream, _) = listener.accept().await.unwrap();
    let (mut calls_again, _conn_again, _serve_again) =
        serve_fake_terminal_hub(stream, behavior).await;
    expect_terminald_handshake(&mut calls_again).await;
    let TerminalCall::AttachTerminal {
        session_id,
        peer: None,
    } = next_terminal_call(&mut calls_again).await
    else {
        panic!("expected the re-attach to find the session gone");
    };
    assert_eq!(session_id, id);
    std::assert_matches!(
        terminal
            .events()
            .recv_timeout(Duration::from_secs(5))
            .unwrap(),
        TerminalUpdate::Exited
    );

    drop(handle);
    let _ = std::fs::remove_file(&socket_path);
}

/// A pane made while the connection is down waits for it: the create it
/// queued is dispatched on the new connection, and the command it sent
/// right away (a view's `WantState`) reaches the attachment that create
/// wires.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pane_made_during_an_outage_gets_its_create_and_first_command_after_the_reconnect() {
    let (socket_path, control_socket) = stub_socket_paths("tdown");
    let listener = bind_stub_listener(&socket_path);
    let handle = TerminaldHandle::start(&socket_path, &control_socket);

    let (stream, _) = listener.accept().await.unwrap();
    let (mut calls, conn, _serve) = serve_fake_terminal_hub(stream, FakeBehavior::default()).await;
    expect_terminald_handshake(&mut calls).await;

    // The connection goes down before any terminal exists; the pane is
    // made while the runtime is reconnecting.
    conn.abort();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let id = Uuid::new_v4();
    let terminal = handle.start_terminal(id, spec());
    terminal.sender().send(TerminalCommand::WantState).unwrap();

    let (stream, _) = listener.accept().await.unwrap();
    let (mut calls_again, _conn_again, _serve_again) =
        serve_fake_terminal_hub(stream, FakeBehavior::default()).await;
    expect_terminald_handshake(&mut calls_again).await;
    let TerminalCall::CreateTerminal {
        session_id,
        mut peer,
        ..
    } = next_terminal_call(&mut calls_again).await
    else {
        panic!("expected the queued create on the new connection");
    };
    assert_eq!(session_id, id);
    let asked = tokio::time::timeout(Duration::from_secs(5), peer.commands.recv())
        .await
        .expect("timed out waiting for the first command")
        .unwrap()
        .expect("a command on the new attachment");
    std::assert_matches!(asked, TerminalCommand::WantState);

    drop(handle);
    let _ = std::fs::remove_file(&socket_path);
}

/// Decision 6's skew insurance, end to end through the runtime: a terminald
/// that negotiates `hello` but cannot answer the first call after it is
/// refused *cleanly* — the runtime stops, and the message names both the
/// daemon's reported `binary_id` and `Reload Terminal Runtime` as the fix,
/// rather than leaving panes attached to a peer this build cannot talk to.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_terminald_that_fails_the_call_after_hello_is_refused_by_name() {
    let (client, server) = tokio::io::duplex(64 * 1024);
    let handle = TerminaldHandle::start_on_stream(client);
    let terminal = handle.start_terminal(Uuid::new_v4(), spec());
    let behavior = FakeBehavior {
        fail_after_hello: true,
        ..FakeBehavior::default()
    };
    let (_calls, _conn, _serve) = serve_fake_terminal_hub(server, behavior).await;

    let update = terminal
        .events()
        .recv_timeout(Duration::from_secs(10))
        .expect("the refusal must reach the pane, not hang");
    let TerminalUpdate::Error(message) = update else {
        panic!("expected the refusal to fan out as an error, got {update:?}");
    };
    assert!(
        message.contains("fake-terminald"),
        "the refusal must name the peer's binary id; error was: {message}"
    );
    assert!(
        message.contains("Reload Terminal Runtime"),
        "the refusal must name the remedy; error was: {message}"
    );
}

fn stub_socket_paths(tag: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    // Keep well under SUN_LEN.
    let short_id = &Uuid::new_v4().simple().to_string()[..8];
    (
        std::env::temp_dir().join(format!("hzn-{tag}-{short_id}.sock")),
        std::env::temp_dir().join(format!("hzn-{tag}-ctl-{short_id}.sock")),
    )
}

/// Binds a fresh stub listener at `path`, removing any stale socket file
/// first -- the same stale-file handling the real daemon's `bind_listener`
/// performs, which matters after simulating a drained daemon's exit (its
/// `std::process::exit(0)` leaves the socket file behind).
fn bind_stub_listener(path: &std::path::Path) -> tokio::net::UnixListener {
    let _ = std::fs::remove_file(path);
    tokio::net::UnixListener::bind(path).unwrap()
}

/// The terminal runtime's own recovery, first step: a terminald whose hub
/// rejects the range is asked, over the version-stable rtc surface, to
/// hand its terminals to its next image, and the reconnect that reaches
/// one it can talk to goes on with it -- no drain.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_range_rejecting_terminald_is_asked_to_hand_over_and_its_next_image_adopted() {
    let (socket_path, control_socket) = stub_socket_paths("thov");
    let listener = bind_stub_listener(&socket_path);
    let handle = TerminaldHandle::start(&socket_path, &control_socket);

    let rejecting = || FakeBehavior {
        reject_hello: true,
        ..FakeBehavior::default()
    };
    let (stream, _) = listener.accept().await.unwrap();
    let (_calls_1, _conn_1, _serve_1) = serve_fake_terminal_hub(stream, rejecting()).await;

    let (stream, _) = listener.accept().await.unwrap();
    let (mut asked, _conn_2, _serve_2) = serve_fake_terminal_hub(stream, rejecting()).await;
    let hand_over = next_terminal_call(&mut asked).await;
    std::assert_matches!(hand_over, TerminalCall::HandOver, "got {hand_over:?}");

    let (stream, _) = listener.accept().await.unwrap();
    let (mut calls, _conn_3, _serve_3) =
        serve_fake_terminal_hub(stream, FakeBehavior::default()).await;
    expect_terminald_handshake(&mut calls).await;

    let list_handle = handle.clone();
    let listed = tokio::task::spawn_blocking(move || list_handle.terminal_list()).await;
    assert_eq!(listed.unwrap(), Ok(Vec::new()));

    drop(handle);
    let _ = std::fs::remove_file(&socket_path);
}

/// The second step: a terminald the runtime still cannot talk to after
/// asking it to hand over is drained, and the respawn is adopted.
/// Terminald was born at v17, so these steps have always covered every
/// stale terminald.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_terminald_still_rejecting_after_the_handover_is_drained_and_the_respawn_adopted() {
    let (socket_path, control_socket) = stub_socket_paths("trej");
    let listener = bind_stub_listener(&socket_path);
    let handle = TerminaldHandle::start(&socket_path, &control_socket);

    let rejecting = || FakeBehavior {
        reject_hello: true,
        ..FakeBehavior::default()
    };
    let (stream, _) = listener.accept().await.unwrap();
    let (_calls_1, _conn_1, _serve_1) = serve_fake_terminal_hub(stream, rejecting()).await;

    let (stream, _) = listener.accept().await.unwrap();
    let (mut asked, _conn_2, _serve_2) = serve_fake_terminal_hub(stream, rejecting()).await;
    let hand_over = next_terminal_call(&mut asked).await;
    std::assert_matches!(hand_over, TerminalCall::HandOver, "got {hand_over:?}");

    let (stream, _) = listener.accept().await.unwrap();
    let (_calls_3, _conn_3, _serve_3) = serve_fake_terminal_hub(stream, rejecting()).await;

    let (stream, _) = listener.accept().await.unwrap();
    let (mut drain_calls, _conn_4, _serve_4) = serve_fake_terminal_hub(stream, rejecting()).await;
    let drain = next_terminal_call(&mut drain_calls).await;
    std::assert_matches!(drain, TerminalCall::Drain, "got {drain:?}");

    drop(listener);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let listener = bind_stub_listener(&socket_path);
    let (stream, _) = listener.accept().await.unwrap();
    let (mut calls, _conn_5, _serve_5) =
        serve_fake_terminal_hub(stream, FakeBehavior::default()).await;
    expect_terminald_handshake(&mut calls).await;

    let list_handle = handle.clone();
    let listed = tokio::task::spawn_blocking(move || list_handle.terminal_list()).await;
    assert_eq!(listed.unwrap(), Ok(Vec::new()));

    drop(handle);
    let _ = std::fs::remove_file(&socket_path);
}

/// Host-side coverage for `TerminaldHandle::broadcast_terminal_color_scheme`
/// (the live theme-apply re-push, and its adoption-path use in
/// `spawn_workspace_restore`/`spawn_terminal_resume` -- both call it only
/// after `attach_terminals` returns, exactly as reproduced here): it must
/// inject a `TerminalCommand::SetColorScheme` into every attached
/// session's command stream and nothing for a session `attach_terminals`
/// reported not-found for (whose route is already dropped by the time the
/// broadcast runs, via `TerminalSessionHandle`'s `Drop`).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn broadcast_terminal_color_scheme_targets_exactly_the_attached_sessions() {
    let (client, server) = tokio::io::duplex(64 * 1024);
    let handle = TerminaldHandle::start_on_stream(client);

    let attached_a = Uuid::new_v4();
    let attached_b = Uuid::new_v4();
    let missing = Uuid::new_v4();
    let behavior = FakeBehavior {
        missing_terminals: vec![missing],
        ..FakeBehavior::default()
    };
    let (mut calls, _conn, _serve) = serve_fake_terminal_hub(server, behavior).await;

    let attach_handle = handle.clone();
    let attached = std::thread::spawn(move || {
        attach_handle.attach_terminals(vec![attached_a, attached_b, missing])
    });

    expect_terminald_handshake(&mut calls).await;
    let mut peers = HashMap::new();
    for _ in 0..3 {
        let TerminalCall::AttachTerminal { session_id, peer } =
            next_terminal_call(&mut calls).await
        else {
            panic!("expected an attach call");
        };
        peers.insert(session_id, peer);
    }
    let sessions = attached.join().unwrap();
    assert_eq!(
        sessions.len(),
        2,
        "only the two attached results should survive"
    );

    // Mirrors `spawn_workspace_restore`/`spawn_terminal_resume`'s own
    // sequencing: the re-push is sent only after `attach_terminals`
    // returns -- by which point `missing`'s route has already been dropped
    // (`TerminalSessionHandle::drop`, on its not-found result above) and
    // both `attached_a`/`attached_b`'s are confirmed live.
    let scheme = TerminalColorScheme::default();
    handle.broadcast_terminal_color_scheme(scheme);

    for id in [attached_a, attached_b] {
        let mut peer = peers.remove(&id).flatten().expect("attached peer");
        let command = tokio::time::timeout(Duration::from_secs(5), peer.commands.recv())
            .await
            .expect("timed out waiting for the SetColorScheme command")
            .unwrap()
            .expect("SetColorScheme command");
        assert_eq!(command, TerminalCommand::SetColorScheme(scheme));
        // Nothing further follows on this stream.
        let extra = tokio::time::timeout(Duration::from_millis(100), peer.commands.recv()).await;
        assert!(extra.is_err(), "unexpected extra command for {id}");
    }
    // The never-attached session has no peer channels at all (its attach
    // returned an error), which is the structural form of "must not
    // receive a push".
    assert!(peers.remove(&missing).flatten().is_none());
}

/// Review fix (size caps), pinning the *measured* oversized-request
/// semantics: the daemon drops a request over `RTC_MAX_REQUEST_BYTES`
/// per-item, so the op fails loudly (the pane gets an error, never a
/// hang) — and because rch latches the remote-send error onto the
/// transported request channel, the connection then tears down. The
/// runtime makes a new connection and goes on with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_oversized_rtc_request_fails_the_op_and_the_runtime_makes_a_new_connection() {
    let (socket_path, control_socket) = stub_socket_paths("tbig");
    let listener = bind_stub_listener(&socket_path);
    let handle = TerminaldHandle::start(&socket_path, &control_socket);

    let (stream, _) = listener.accept().await.unwrap();
    let (mut calls, _conn, _serve) = serve_fake_terminal_hub(stream, FakeBehavior::default()).await;
    expect_terminald_handshake(&mut calls).await;

    // A spawn spec far over the 64 KiB request cap.
    let mut oversized = spec();
    oversized.args = vec!["x".repeat(200 * 1024)];
    let terminal = handle.start_terminal(Uuid::new_v4(), oversized);
    let update = terminal
        .events()
        .recv_timeout(Duration::from_secs(10))
        .expect("the oversized create must fail loudly, not hang");
    std::assert_matches!(
        update,
        TerminalUpdate::Error(_),
        "expected a create failure, got {update:?}"
    );

    // The latched request channel ends the connection; the runtime makes
    // a new one, on which a later terminal is created.
    let (stream, _) = listener.accept().await.unwrap();
    let (mut calls_again, _conn_again, _serve_again) =
        serve_fake_terminal_hub(stream, FakeBehavior::default()).await;
    expect_terminald_handshake(&mut calls_again).await;
    let late = handle.start_terminal(Uuid::new_v4(), spec());
    let TerminalCall::CreateTerminal { peer, .. } = next_terminal_call(&mut calls_again).await
    else {
        panic!("expected the later terminal's create on the new connection");
    };
    peer.events
        .send(TerminalUpdate::Output(b"after".to_vec()))
        .await
        .unwrap();
    recv_output(late.events(), b"after").await;

    drop(handle);
    let _ = std::fs::remove_file(&socket_path);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn replacing_a_terminal_handle_keeps_the_new_wire_attachment_live() {
    let (client, server) = tokio::io::duplex(64 * 1024);
    let terminald = TerminaldHandle::start_on_stream(client);
    let id = Uuid::new_v4();
    let old = terminald.start_terminal(id, spec());
    let (mut calls, _conn, _serve) = serve_fake_terminal_hub(server, FakeBehavior::default()).await;
    expect_terminald_handshake(&mut calls).await;
    let TerminalCall::CreateTerminal {
        peer: _old_peer, ..
    } = next_terminal_call(&mut calls).await
    else {
        panic!("expected the old attachment");
    };
    let attacher = terminald.clone();
    let attached = tokio::task::spawn_blocking(move || attacher.attach_terminals(vec![id]));
    let TerminalCall::AttachTerminal {
        peer: Some(mut peer),
        ..
    } = next_terminal_call(&mut calls).await
    else {
        panic!("expected the replacement attachment");
    };
    let (_, current) = attached.await.unwrap().pop().unwrap();
    drop(old);
    let output = TerminalUpdate::Output(b"replacement".to_vec());
    peer.events.send(output).await.unwrap();
    recv_output(current.events(), b"replacement").await;
    peer.events
        .send(TerminalUpdate::Error("current diagnostic".into()))
        .await
        .unwrap();
    std::assert_matches!(
        current.events().recv_timeout(Duration::from_secs(5)).unwrap(), TerminalUpdate::Error(message) if message == "current diagnostic"
    );
    let input = TerminalCommand::Input(b"still attached".to_vec());
    current.sender().send(input.clone()).unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), peer.commands.recv())
            .await
            .unwrap()
            .unwrap(),
        Some(input)
    );
}

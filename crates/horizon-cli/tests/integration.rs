//! Integration tests against a stub control-plane server: a real
//! `std::os::unix::net::UnixListener` speaking `horizon_control::wire`
//! directly, standing in for Horizon's control endpoint (per the task's
//! instruction: "本物の Horizon には繋がない"). Drives `horizon_cli::run`
//! (the same entry point `main.rs` calls) end to end -- socket resolution,
//! handshake, one invoke/query round trip, `Rejected` handling, the id
//! echo, and the destructive `--yes` path -- exactly as a real invocation
//! would, minus the process boundary.

use std::io::{BufReader, Read};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::thread;

use horizon_control::contract::{
    CONTROL_VERSION, Envelope, EnvelopeBody, ErrorMessage, HelloAck, Rejected, SessionEntry,
    Sessions, State,
};
use horizon_control::wire;

/// One accepted connection's worth of stub-server behavior: read `hello`,
/// reply per `hello_reply`, then read/reply pairs from `exchanges` in
/// order. Runs on its own thread so the test's own call into
/// `horizon_cli::run` can block on the connection like a real client would.
fn stub_server(socket_path: PathBuf, hello_reply: EnvelopeBody, exchanges: Vec<EnvelopeBody>) {
    let listener = UnixListener::bind(&socket_path).expect("bind stub socket");
    thread::spawn(move || {
        let (stream, _addr) = listener.accept().expect("accept one connection");
        serve_one_connection(stream, hello_reply, exchanges);
    });
}

fn serve_one_connection(
    stream: UnixStream,
    hello_reply: EnvelopeBody,
    exchanges: Vec<EnvelopeBody>,
) {
    let mut writer = stream.try_clone().expect("clone stream for writing");
    let mut reader = BufReader::new(stream);

    let hello = wire::read_envelope(&mut reader)
        .expect("read hello")
        .expect("connection open for hello");
    wire::write_envelope(&mut writer, &Envelope::new(hello.id, hello_reply)).unwrap();

    for reply_body in exchanges {
        let Some(request) = wire::read_envelope(&mut reader).expect("read request") else {
            break;
        };
        wire::write_envelope(&mut writer, &Envelope::new(request.id, reply_body)).unwrap();
    }
}

// Keep socket paths well under SUN_LEN (~104 bytes on macOS):
// temp_dir() alone is ~50 bytes, so long descriptive names push bind()
// into `InvalidInput`.
fn temp_socket_path(label: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("hzn-ctl-{label}-{:x}.sock", nanos & 0xffff_ffff))
}

fn our_hello_ack() -> EnvelopeBody {
    EnvelopeBody::HelloAck(HelloAck {
        control_version: CONTROL_VERSION,
        binary_id: "horizon-stub 0.0.0".to_string(),
        capabilities: vec!["sessions".to_string(), "state".to_string()],
    })
}

/// The state the client asks for before every request, with nothing
/// destructive listed.
fn neutral_state() -> EnvelopeBody {
    EnvelopeBody::State(State {
        tab_count: 0,
        visible_pane_count: 0,
        has_active_session: false,
        detached_session_count: 0,
        has_pending_approval: false,
        has_turn_in_flight: false,
        destructive_commands: vec![],
    })
}

/// Answers the state query `horizon_cli::run` sends first, then reads the
/// request the invocation itself makes.
fn answer_state_and_read_request(
    reader: &mut impl std::io::BufRead,
    writer: &mut impl std::io::Write,
) -> Envelope {
    let state = wire::read_envelope(reader).unwrap().unwrap();
    assert!(
        matches!(&state.body, EnvelopeBody::Query(query) if query.what == "state"),
        "expected the state query, got {:?}",
        state.body
    );
    wire::write_envelope(writer, &Envelope::new(state.id, neutral_state())).unwrap();
    wire::read_envelope(reader).unwrap().unwrap()
}

/// Runs `horizon_cli::run` with a fixed, never-asked confirmation callback
/// (tests that need the interactive path pass their own `ask` inline
/// instead) and returns `(exit_code, stdout, stderr)`.
fn run_ctl(args: &[&str], socket_path: &Path, stdin_is_tty: bool) -> (u8, String, String) {
    let mut stdin = std::io::empty();
    run_ctl_with_ask(args, socket_path, stdin_is_tty, &mut stdin, &mut |_| {
        panic!("ask() should not be called in this test")
    })
}

fn run_ctl_with_ask(
    args: &[&str],
    socket_path: &Path,
    stdin_is_tty: bool,
    stdin: &mut impl Read,
    ask: &mut impl FnMut(&str) -> bool,
) -> (u8, String, String) {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let code = horizon_cli::run(
        &args,
        Some(socket_path.display().to_string()),
        None,
        &mut stdout,
        &mut stderr,
        stdin,
        stdin_is_tty,
        ask,
    );
    (
        code,
        String::from_utf8(stdout).unwrap(),
        String::from_utf8(stderr).unwrap(),
    )
}

/// Like [`run_ctl`] but also injects an `env_session_id` (the
/// `HORIZON_SESSION_ID` env var), so tests can verify the issuer-session-id
/// propagation (issue 013).
fn run_ctl_with_session(
    args: &[&str],
    socket_path: &Path,
    stdin_is_tty: bool,
    env_session_id: Option<&str>,
) -> (u8, String, String) {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut stdin = std::io::empty();
    let code = horizon_cli::run(
        &args,
        Some(socket_path.display().to_string()),
        env_session_id.map(str::to_string),
        &mut stdout,
        &mut stderr,
        &mut stdin,
        stdin_is_tty,
        &mut |_| panic!("ask() should not be called in this test"),
    );
    (
        code,
        String::from_utf8(stdout).unwrap(),
        String::from_utf8(stderr).unwrap(),
    )
}

#[test]
fn sessions_query_round_trips_through_the_handshake() {
    let socket_path = temp_socket_path("sessions");
    stub_server(
        socket_path.clone(),
        our_hello_ack(),
        vec![
            neutral_state(),
            EnvelopeBody::Sessions(Sessions {
                sessions: vec![SessionEntry {
                    session_id: "s-1".to_string(),
                    kind: "agent".to_string(),
                    attached: true,
                    title: "agent: fix bug".to_string(),
                    activity: None,
                }],
            }),
        ],
    );

    let (code, stdout, stderr) = run_ctl(&["sessions"], &socket_path, false);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout, "s-1  agent  attached  agent: fix bug\n");

    let _ = std::fs::remove_file(&socket_path);
}

#[test]
fn state_query_supports_json_output() {
    let socket_path = temp_socket_path("state-json");
    stub_server(
        socket_path.clone(),
        our_hello_ack(),
        vec![
            neutral_state(),
            EnvelopeBody::State(State {
                tab_count: 2,
                visible_pane_count: 3,
                has_active_session: true,
                detached_session_count: 1,
                has_pending_approval: false,
                has_turn_in_flight: true,
                destructive_commands: vec!["terminate-session".to_string()],
            }),
        ],
    );

    let (code, stdout, stderr) = run_ctl(&["--json", "state"], &socket_path, false);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("\"kind\": \"state\""));
    assert!(stdout.contains("\"tab_count\": 2"));

    let _ = std::fs::remove_file(&socket_path);
}

#[test]
fn invoke_new_terminal_reports_ok() {
    let socket_path = temp_socket_path("new-terminal");
    stub_server(
        socket_path.clone(),
        our_hello_ack(),
        vec![neutral_state(), EnvelopeBody::Ok { session_id: None }],
    );

    let (code, stdout, stderr) = run_ctl(&["new", "terminal"], &socket_path, false);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout, "OK\n");

    let _ = std::fs::remove_file(&socket_path);
}

#[test]
fn new_agent_with_prompt_reaches_the_server_and_reports_ok() {
    let socket_path = temp_socket_path("new-agent-prompt");
    let listener = UnixListener::bind(&socket_path).expect("bind stub socket");
    let received_command: std::sync::Arc<std::sync::Mutex<Option<(String, serde_json::Value)>>> =
        std::sync::Arc::default();
    let received_command_clone = received_command.clone();
    thread::spawn(move || {
        let (stream, _addr) = listener.accept().unwrap();
        let mut writer = stream.try_clone().unwrap();
        let mut reader = BufReader::new(stream);

        let hello = wire::read_envelope(&mut reader).unwrap().unwrap();
        wire::write_envelope(&mut writer, &Envelope::new(hello.id, our_hello_ack())).unwrap();

        let request = answer_state_and_read_request(&mut reader, &mut writer);
        if let EnvelopeBody::Invoke(invoke) = request.body {
            *received_command_clone.lock().unwrap() = Some((invoke.command, invoke.args));
        }
        wire::write_envelope(
            &mut writer,
            &Envelope::new(request.id, EnvelopeBody::Ok { session_id: None }),
        )
        .unwrap();
    });

    let (code, stdout, stderr) = run_ctl(
        &["new", "agent", "--prompt", "fix the bug"],
        &socket_path,
        false,
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout, "OK\n");

    let received = received_command
        .lock()
        .unwrap()
        .clone()
        .expect("server saw a request");
    assert_eq!(received.0, "new");
    // (Where the caller is goes with it: a file among what is given is a
    // path from there.)
    let directory = std::env::current_dir().unwrap();
    assert_eq!(
        received.1,
        serde_json::json!({
            "plugin": "agent",
            "arguments": [],
            "named": { "prompt": "fix the bug" },
            "directory": directory.display().to_string(),
            "activate": false
        })
    );

    let _ = std::fs::remove_file(&socket_path);
}

#[test]
fn new_agent_reports_created_session_id_in_json_output() {
    let socket_path = temp_socket_path("new-agent-json-id");
    stub_server(
        socket_path.clone(),
        our_hello_ack(),
        vec![
            neutral_state(),
            EnvelopeBody::Ok {
                session_id: Some("00000000-0000-0000-0000-000000000001".to_string()),
            },
        ],
    );

    let (code, stdout, stderr) = run_ctl(&["--json", "new", "agent"], &socket_path, false);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("\"kind\": \"ok\""), "stdout: {stdout}");
    assert!(
        stdout.contains("\"session_id\": \"00000000-0000-0000-0000-000000000001\""),
        "stdout: {stdout}"
    );

    let _ = std::fs::remove_file(&socket_path);
}

#[test]
fn rejected_handshake_is_reported_and_exits_with_a_server_error_code() {
    let socket_path = temp_socket_path("rejected");
    stub_server(
        socket_path.clone(),
        EnvelopeBody::Rejected(Rejected {
            reason: "control version mismatch".to_string(),
        }),
        vec![],
    );

    let (code, stdout, stderr) = run_ctl(&["sessions"], &socket_path, false);
    assert_eq!(code, 1);
    assert!(stdout.is_empty());
    assert!(
        stderr.contains("control version mismatch"),
        "stderr: {stderr}"
    );

    let _ = std::fs::remove_file(&socket_path);
}

#[test]
fn server_error_reply_is_reported_and_exits_with_a_server_error_code() {
    let socket_path = temp_socket_path("server-error");
    stub_server(
        socket_path.clone(),
        our_hello_ack(),
        vec![
            neutral_state(),
            EnvelopeBody::Error(ErrorMessage {
                message: "no such session".to_string(),
            }),
        ],
    );

    let (code, _stdout, stderr) = run_ctl(&["cancel-turn", "s-1"], &socket_path, false);
    assert_eq!(code, 1);
    assert!(stderr.contains("no such session"), "stderr: {stderr}");

    let _ = std::fs::remove_file(&socket_path);
}

#[test]
fn a_send_that_fails_is_reported_and_exits_with_a_server_error_code() {
    let socket_path = temp_socket_path("send-error");
    stub_server(
        socket_path.clone(),
        our_hello_ack(),
        vec![
            neutral_state(),
            EnvelopeBody::Error(ErrorMessage {
                message: "the session s-1 is not running".to_string(),
            }),
        ],
    );

    let (code, _stdout, stderr) = run_ctl(&["send", "s-1", "hello"], &socket_path, false);
    assert_eq!(code, 1);
    assert!(
        stderr.contains("the session s-1 is not running"),
        "stderr: {stderr}"
    );

    let _ = std::fs::remove_file(&socket_path);
}

#[test]
fn response_id_mismatch_is_detected_as_a_protocol_violation() {
    let socket_path = temp_socket_path("id-mismatch");
    let listener = UnixListener::bind(&socket_path).expect("bind stub socket");
    thread::spawn(move || {
        let (stream, _addr) = listener.accept().unwrap();
        let mut writer = stream.try_clone().unwrap();
        let mut reader = BufReader::new(stream);

        let hello = wire::read_envelope(&mut reader).unwrap().unwrap();
        // Deliberately reply with the wrong id to prove the client catches
        // it instead of blindly trusting response ordering.
        wire::write_envelope(&mut writer, &Envelope::new(hello.id + 41, our_hello_ack())).unwrap();
    });

    let (code, _stdout, stderr) = run_ctl(&["sessions"], &socket_path, false);
    assert_eq!(code, 1);
    assert!(stderr.contains("id mismatch"), "stderr: {stderr}");

    let _ = std::fs::remove_file(&socket_path);
}

#[test]
fn destructive_subcommand_without_yes_is_refused_when_not_a_tty() {
    let socket_path = temp_socket_path("destructive-no-yes");
    stub_server(
        socket_path.clone(),
        our_hello_ack(),
        vec![EnvelopeBody::State(State {
            tab_count: 0,
            visible_pane_count: 0,
            has_active_session: false,
            detached_session_count: 1,
            has_pending_approval: false,
            has_turn_in_flight: false,
            destructive_commands: vec!["terminate-all-detached-sessions".to_string()],
        })],
    );

    let (code, stdout, stderr) = run_ctl(&["terminate-all-detached-sessions"], &socket_path, false);
    assert_eq!(code, 1);
    assert!(stdout.is_empty());
    assert!(stderr.contains("--yes"), "stderr: {stderr}");

    let _ = std::fs::remove_file(&socket_path);
}

#[test]
fn destructive_subcommand_with_yes_proceeds_without_a_tty() {
    let socket_path = temp_socket_path("destructive-yes");
    stub_server(
        socket_path.clone(),
        our_hello_ack(),
        vec![
            EnvelopeBody::State(State {
                tab_count: 0,
                visible_pane_count: 0,
                has_active_session: false,
                detached_session_count: 1,
                has_pending_approval: false,
                has_turn_in_flight: false,
                destructive_commands: vec!["terminate-all-detached-sessions".to_string()],
            }),
            EnvelopeBody::Ok { session_id: None },
        ],
    );

    let (code, stdout, stderr) = run_ctl(
        &["terminate-all-detached-sessions", "--yes"],
        &socket_path,
        false,
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout, "OK\n");

    let _ = std::fs::remove_file(&socket_path);
}

#[test]
fn destructive_subcommand_not_listed_by_the_server_skips_confirmation() {
    // The server's `destructive_commands` doesn't (yet) list
    // `terminate-session` -- e.g. an older server build -- so `horizon-cli`
    // should not block a non-tty caller lacking `--yes`.
    let socket_path = temp_socket_path("destructive-not-listed");
    stub_server(
        socket_path.clone(),
        our_hello_ack(),
        vec![
            EnvelopeBody::State(State {
                tab_count: 0,
                visible_pane_count: 0,
                has_active_session: false,
                detached_session_count: 0,
                has_pending_approval: false,
                has_turn_in_flight: false,
                destructive_commands: vec![],
            }),
            EnvelopeBody::Ok { session_id: None },
        ],
    );

    let (code, stdout, stderr) = run_ctl(&["terminate-session", "s-1"], &socket_path, false);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout, "OK\n");

    let _ = std::fs::remove_file(&socket_path);
}

#[test]
fn destructive_subcommand_on_a_tty_asks_and_honors_the_answer() {
    let socket_path = temp_socket_path("destructive-tty");
    stub_server(
        socket_path.clone(),
        our_hello_ack(),
        vec![
            EnvelopeBody::State(State {
                tab_count: 0,
                visible_pane_count: 0,
                has_active_session: false,
                detached_session_count: 1,
                has_pending_approval: false,
                has_turn_in_flight: false,
                destructive_commands: vec!["terminate-all-detached-sessions".to_string()],
            }),
            EnvelopeBody::Ok { session_id: None },
        ],
    );

    let mut asked_for = None;
    let mut stdin = std::io::empty();
    let (code, stdout, stderr) = run_ctl_with_ask(
        &["terminate-all-detached-sessions"],
        &socket_path,
        true,
        &mut stdin,
        &mut |name| {
            asked_for = Some(name.to_string());
            true
        },
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout, "OK\n");
    assert_eq!(
        asked_for.as_deref(),
        Some("terminate-all-detached-sessions")
    );

    let _ = std::fs::remove_file(&socket_path);
}

#[test]
fn a_socket_with_no_listener_is_a_clear_connection_error_not_a_panic() {
    // Deliberately an explicit `--socket` to a path nothing is bound to,
    // rather than leaving both `--socket` and `HORIZON_SOCKET` unset: since
    // the Second revision's fixed default path is real and per-user (see
    // `cli::resolve_socket_path`), leaving both unset in a test would race
    // whatever real Horizon instance happens to be running on this machine
    // instead of deterministically exercising the "nothing is listening"
    // path this test means to cover.
    let socket_path = temp_socket_path("no-listener");
    let args: Vec<String> = vec![
        "--socket".to_string(),
        socket_path.display().to_string(),
        "sessions".to_string(),
    ];
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut stdin = std::io::empty();
    let code = horizon_cli::run(
        &args,
        None,
        None,
        &mut stdout,
        &mut stderr,
        &mut stdin,
        false,
        &mut |_| false,
    );
    assert_eq!(code, 1);
    assert!(
        String::from_utf8(stderr)
            .unwrap()
            .contains("failed to connect"),
        "expected a clear connection-failure message"
    );
}

#[test]
fn new_agent_carries_the_issuer_session_id_in_the_wire_args() {
    // Issue 013: the CLI must carry the dispatching pane's session id
    // (HORIZON_SESSION_ID) as the "issuer" wire key so the shell starts
    // the new session where the issuer is, not where the focused pane is.
    let socket_path = temp_socket_path("new-agent-issuer");
    let listener = UnixListener::bind(&socket_path).expect("bind stub socket");
    let received_command: std::sync::Arc<std::sync::Mutex<Option<(String, serde_json::Value)>>> =
        std::sync::Arc::default();
    let received_command_clone = received_command.clone();
    thread::spawn(move || {
        let (stream, _addr) = listener.accept().unwrap();
        let mut writer = stream.try_clone().unwrap();
        let mut reader = BufReader::new(stream);

        let hello = wire::read_envelope(&mut reader).unwrap().unwrap();
        wire::write_envelope(&mut writer, &Envelope::new(hello.id, our_hello_ack())).unwrap();

        let request = answer_state_and_read_request(&mut reader, &mut writer);
        if let EnvelopeBody::Invoke(invoke) = request.body {
            *received_command_clone.lock().unwrap() = Some((invoke.command, invoke.args));
        }
        wire::write_envelope(
            &mut writer,
            &Envelope::new(request.id, EnvelopeBody::Ok { session_id: None }),
        )
        .unwrap();
    });

    let issuer_id = "00000000-0000-0000-0000-000000000abc";
    let (code, _stdout, stderr) = run_ctl_with_session(
        &["new", "agent", "--prompt", "fix the bug"],
        &socket_path,
        false,
        Some(issuer_id),
    );
    assert_eq!(code, 0, "stderr: {stderr}");

    let received = received_command
        .lock()
        .unwrap()
        .clone()
        .expect("server saw a request");
    assert_eq!(received.0, "new");
    assert_eq!(received.1["plugin"], "agent");
    assert_eq!(received.1["named"]["prompt"], "fix the bug");
    assert_eq!(received.1["issuer"], issuer_id);
    assert!(received.1.get("split").is_none());

    let _ = std::fs::remove_file(&socket_path);
}

#[test]
fn usage_error_exits_with_code_two() {
    let args: Vec<String> = vec!["new".to_string()];
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut stdin = std::io::empty();
    let code = horizon_cli::run(
        &args,
        Some("/tmp/should-not-be-used.sock".to_string()),
        None,
        &mut stdout,
        &mut stderr,
        &mut stdin,
        false,
        &mut |_| panic!("must not get far enough to ask"),
    );
    assert_eq!(code, 2);
}

#[test]
fn send_with_text_arg_reaches_the_server_and_reports_ok() {
    let socket_path = temp_socket_path("send-text");
    let listener = UnixListener::bind(&socket_path).expect("bind stub socket");
    let received_command: std::sync::Arc<std::sync::Mutex<Option<(String, serde_json::Value)>>> =
        std::sync::Arc::default();
    let received_command_clone = received_command.clone();
    thread::spawn(move || {
        let (stream, _addr) = listener.accept().unwrap();
        let mut writer = stream.try_clone().unwrap();
        let mut reader = BufReader::new(stream);

        let hello = wire::read_envelope(&mut reader).unwrap().unwrap();
        wire::write_envelope(&mut writer, &Envelope::new(hello.id, our_hello_ack())).unwrap();

        let request = answer_state_and_read_request(&mut reader, &mut writer);
        if let EnvelopeBody::Invoke(invoke) = request.body {
            *received_command_clone.lock().unwrap() = Some((invoke.command, invoke.args));
        }
        wire::write_envelope(
            &mut writer,
            &Envelope::new(request.id, EnvelopeBody::Ok { session_id: None }),
        )
        .unwrap();
    });

    let mut stdin = std::io::empty();
    let (code, stdout, stderr) = run_ctl_with_ask(
        &["send", "s-1", "fix the bug"],
        &socket_path,
        false,
        &mut stdin,
        &mut |_| panic!("ask() should not be called in this test"),
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout, "OK\n");

    let received = received_command
        .lock()
        .unwrap()
        .clone()
        .expect("server saw a request");
    // (The agent extension's command, its arguments WAVE text.)
    assert_eq!(received.0, "plugin-command");
    assert_eq!(
        received.1,
        serde_json::json!({
            "extension": "agent", "name": "send", "arguments": [r#""s-1""#, r#""fix the bug""#],
        })
    );

    let _ = std::fs::remove_file(&socket_path);
}

#[test]
fn send_without_text_arg_reads_stdin_for_the_body() {
    let socket_path = temp_socket_path("send-stdin");
    let listener = UnixListener::bind(&socket_path).expect("bind stub socket");
    let received_command: std::sync::Arc<std::sync::Mutex<Option<(String, serde_json::Value)>>> =
        std::sync::Arc::default();
    let received_command_clone = received_command.clone();
    thread::spawn(move || {
        let (stream, _addr) = listener.accept().unwrap();
        let mut writer = stream.try_clone().unwrap();
        let mut reader = BufReader::new(stream);

        let hello = wire::read_envelope(&mut reader).unwrap().unwrap();
        wire::write_envelope(&mut writer, &Envelope::new(hello.id, our_hello_ack())).unwrap();

        let request = answer_state_and_read_request(&mut reader, &mut writer);
        if let EnvelopeBody::Invoke(invoke) = request.body {
            *received_command_clone.lock().unwrap() = Some((invoke.command, invoke.args));
        }
        wire::write_envelope(
            &mut writer,
            &Envelope::new(request.id, EnvelopeBody::Ok { session_id: None }),
        )
        .unwrap();
    });

    let mut stdin = std::io::Cursor::new("multi\nline\nbrief".as_bytes().to_vec());
    let (code, stdout, stderr) = run_ctl_with_ask(
        &["send", "s-1"],
        &socket_path,
        false,
        &mut stdin,
        &mut |_| panic!("ask() should not be called in this test"),
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout, "OK\n");

    let received = received_command
        .lock()
        .unwrap()
        .clone()
        .expect("server saw a request");
    // (The agent extension's command, its arguments WAVE text.)
    assert_eq!(received.0, "plugin-command");
    assert_eq!(
        received.1,
        serde_json::json!({
            "extension": "agent", "name": "send", "arguments": [r#""s-1""#, r#""multi\nline\nbrief""#],
        })
    );

    let _ = std::fs::remove_file(&socket_path);
}

#[test]
fn send_with_empty_stdin_is_a_usage_error() {
    // No server needed: the empty-text check fires before the connection.
    let socket_path = temp_socket_path("send-empty-stdin");
    let mut stdin = std::io::empty();
    let (code, _stdout, stderr) = run_ctl_with_ask(
        &["send", "s-1"],
        &socket_path,
        false,
        &mut stdin,
        &mut |_| panic!("ask() should not be called in this test"),
    );
    assert_eq!(code, 2);
    assert!(stderr.contains("non-empty text"), "stderr: {stderr}");
}

#[test]
fn send_with_empty_text_arg_is_a_usage_error() {
    // No server needed: the empty-text check fires before the connection.
    let socket_path = temp_socket_path("send-empty-text");
    let mut stdin = std::io::empty();
    let (code, _stdout, stderr) = run_ctl_with_ask(
        &["send", "s-1", ""],
        &socket_path,
        false,
        &mut stdin,
        &mut |_| panic!("ask() should not be called in this test"),
    );
    assert_eq!(code, 2);
    assert!(stderr.contains("non-empty text"), "stderr: {stderr}");
}

/// A write to the board is handed to the running Horizon's board, the
/// board's one writer, as its command `write` with the project and the
/// write as JSON; what it answers is what is said.
#[test]
fn a_board_write_is_handed_to_the_running_horizons_board() {
    let socket_path = temp_socket_path("board-write");
    // (A data home of the test's own: the board's file is read there.)
    let data = std::env::temp_dir().join(format!("hz-cli-board-{}", std::process::id()));
    // SAFETY: nextest runs each test in a process of its own.
    unsafe { std::env::set_var("HORIZON_DATA_HOME", &data) };
    let listener = UnixListener::bind(&socket_path).expect("bind stub socket");
    let received: std::sync::Arc<std::sync::Mutex<Option<serde_json::Value>>> =
        std::sync::Arc::default();
    let seen = received.clone();
    thread::spawn(move || {
        let (stream, _addr) = listener.accept().unwrap();
        let mut writer = stream.try_clone().unwrap();
        let mut reader = BufReader::new(stream);
        let hello = wire::read_envelope(&mut reader).unwrap().unwrap();
        wire::write_envelope(&mut writer, &Envelope::new(hello.id, our_hello_ack())).unwrap();
        let request = wire::read_envelope(&mut reader).unwrap().unwrap();
        if let EnvelopeBody::Invoke(invoke) = request.body {
            assert_eq!(invoke.command, "plugin-command");
            *seen.lock().unwrap() = Some(invoke.args);
        }
        let item = horizon_board::Item {
            id: 9,
            title: "a task".to_string(),
            ..horizon_board::Item::default()
        };
        let reply = horizon_board::write::Reply::Item(item);
        let text = serde_json::to_string(&reply).unwrap();
        wire::write_envelope(
            &mut writer,
            &Envelope::new(request.id, EnvelopeBody::Answered { text }),
        )
        .unwrap();
    });

    let (code, stdout, stderr) = run_ctl(&["board", "add", "a task"], &socket_path, false);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(
        stdout.contains("#9") && stdout.contains("a task"),
        "{stdout}"
    );

    let args = received.lock().unwrap().clone().expect("the write");
    assert_eq!(args["extension"], "board");
    assert_eq!(args["name"], "write");
    let arguments = args["arguments"].as_array().unwrap();
    let project = horizon_project::project_root(&std::env::current_dir().unwrap()).unwrap();
    assert_eq!(arguments[0], format!("{:?}", project.display().to_string()));
    let written: String = serde_json::from_str(&format!(
        "\"{}\"",
        arguments[1].as_str().unwrap().trim_matches('"')
    ))
    .unwrap();
    let request: horizon_board::write::Request = serde_json::from_str(&written).unwrap();
    std::assert_matches!(request, horizon_board::write::Request::Add { title, .. } if title == "a task");

    let _ = std::fs::remove_file(&socket_path);
    let _ = std::fs::remove_dir_all(&data);
}

/// With no Horizon running, a write to the board is refused, and says so.
#[test]
fn a_board_write_with_no_horizon_running_says_so() {
    let socket_path = temp_socket_path("board-none");
    let data = std::env::temp_dir().join(format!("hz-cli-board-none-{}", std::process::id()));
    // SAFETY: nextest runs each test in a process of its own.
    unsafe { std::env::set_var("HORIZON_DATA_HOME", &data) };
    let (code, _, stderr) = run_ctl(&["board", "add", "a task"], &socket_path, false);
    assert_eq!(code, 1);
    assert!(stderr.contains("the running Horizon"), "{stderr}");
}

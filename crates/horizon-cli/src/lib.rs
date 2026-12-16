//! `horizon-cli`: the CLI client for Horizon's Unix-socket control plane --
//! see `docs/cli-control-plane-design.md` and the frozen contract crate,
//! `crates/horizon-control`. As of the design doc's Second revision
//! ("Single binary, subcommand client"), this crate has no binary of its
//! own -- the root `horizon` binary's entry point (`src/entry.rs`, which
//! `src/main.rs` calls) is the thin argv/env/stdio wrapper that calls
//! [`run`] when it sees a subcommand and opens the GUI otherwise.
//!
//! Kept as a library so `tests/integration.rs` can drive [`run`] directly
//! against a stub control-plane server (a real
//! `std::os::unix::net::UnixListener`, not the real Horizon) without
//! spawning a subprocess, and so every other piece of logic ([`cli`],
//! [`commands`], [`client`], [`confirm`], [`output`]) is independently
//! unit-testable, colocated with its own module.

mod board;
mod cli;
mod client;
mod commands;
pub mod confirm;
mod flows;
mod mcp;
mod output;

use std::io::{BufReader, Read, Write};
use std::os::unix::net::UnixStream;

/// Runs `future` on the one tokio runtime a CLI invocation makes -- a
/// current-thread one, since the CLI is a plain synchronous process -- or
/// says why none could be made.
pub(crate) fn block_on<F: std::future::Future>(future: F) -> std::io::Result<F::Output> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    Ok(runtime.block_on(future))
}

/// Says `error: <message>` on stderr and gives the exit code a runtime
/// failure ends with.
pub(crate) fn error_exit(stderr: &mut impl Write, message: impl std::fmt::Display) -> u8 {
    let _ = writeln!(stderr, "error: {message}");
    1
}

/// Fills in `send`'s text when the caller left it out: an explicit
/// positional argument wins, otherwise stdin is read to EOF (the
/// multi-line-brief pasting use case). Empty input -- an empty explicit
/// argument or an empty stdin -- is a usage error, as `parse`'s argv
/// problems are. After this, `text` is `Some(non_empty)`. The error is the
/// exit code the failure ends with.
fn resolve_send_text(
    subcommand: &mut cli::Subcommand,
    stdin: &mut impl Read,
    stderr: &mut impl Write,
) -> Result<(), u8> {
    let cli::Subcommand::Send { text, .. } = subcommand else {
        return Ok(());
    };
    if text.is_none() {
        let mut buf = String::new();
        if let Err(err) = stdin.read_to_string(&mut buf) {
            return Err(error_exit(stderr, format!("failed to read stdin: {err}")));
        }
        *text = Some(buf);
    }
    if text.as_ref().is_none_or(|t| t.is_empty()) {
        let _ = writeln!(
            stderr,
            "{}",
            cli::UsageError("send requires non-empty text".to_string())
        );
        return Err(2);
    }
    Ok(())
}

/// Fills in the paths a subcommand takes from where the caller is: `new`'s
/// files, and so the project a wiki's page is of, and `extension use`'s
/// component.
fn resolve_caller_paths(subcommand: &mut cli::Subcommand) {
    match subcommand {
        cli::Subcommand::New { directory, .. } => {
            *directory = std::env::current_dir().unwrap_or_default();
        }
        cli::Subcommand::ExtensionUse { file } => {
            let from = std::env::current_dir().unwrap_or_default();
            *file = from.join(&*file).to_string_lossy().into_owned();
        }
        _ => {}
    }
}

/// Runs one `horizon-cli` invocation end to end and returns the process
/// exit code:
///
/// - `0`: success.
/// - `1`: connection/handshake/server failure, or a destructive subcommand
///   that was declined (interactively) or lacked `--yes` (non-interactively)
///   -- all of these only become knowable *after* argv was already accepted
///   and (for the destructive case) a live `state` query answered.
/// - `2`: a pure usage error -- [`cli::parse`] rejected argv without ever
///   touching the network, or `send` resolved an empty message body (an
///   empty explicit argument or an empty stdin).
///
/// `stdout`/`stderr`/`stdin` and `ask` are injected so tests can capture output
/// without redirecting the process's real streams and can script the
/// interactive-confirmation answer without a real tty; `stdin` feeds `send`'s
/// stdin-fallback text (the multi-line-brief pasting use case);
/// `stdin_is_tty` is
/// injected for the same reason (`std::io::IsTerminal` on a piped test
/// stdin is always `false`, so a test proving the *interactive* path needs
/// to say so explicitly). `env_socket`/`env_session_id` are the two real
/// `std::env::var` reads (`HORIZON_SOCKET`/`HORIZON_SESSION_ID`), done by
/// the caller so this function stays a pure mapping from its arguments to
/// an exit code plus writes to `stdout`/`stderr`.
#[expect(clippy::too_many_arguments)]
pub fn run(
    args: &[String],
    env_socket: Option<String>,
    env_session_id: Option<String>,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
    stdin: &mut impl Read,
    stdin_is_tty: bool,
    ask: &mut impl FnMut(&str) -> bool,
) -> u8 {
    // The `board` family reads the local events.jsonl itself and hands its
    // writes to the running Horizon's board (`board::through`).
    // Intercepted before `cli::parse` because board's own flags (--body,
    // --after, …) would be rejected by its guard.
    let socket = cli::resolve_socket_path(None, env_socket.clone());
    if let Some(code) = board::try_run(args, &socket, stdout, stderr) {
        return code;
    }
    // `mcp` serves over the process's own standard input and output.
    if let Some(code) = mcp::try_run(args, stderr) {
        return code;
    }

    let mut parsed = match cli::parse(args) {
        Ok(parsed) => parsed,
        Err(err) => {
            let _ = writeln!(stderr, "{err}");
            return 2;
        }
    };

    if let Err(code) = resolve_send_text(&mut parsed.subcommand, stdin, stderr) {
        return code;
    }
    resolve_caller_paths(&mut parsed.subcommand);

    let resolved_split = match cli::resolved_split_for(&parsed.subcommand, env_session_id.clone()) {
        Ok(resolved) => resolved,
        Err(message) => return error_exit(stderr, message),
    };

    let socket_path = cli::resolve_socket_path(parsed.global.socket.clone(), env_socket);

    let stream = match UnixStream::connect(&socket_path) {
        Ok(stream) => stream,
        Err(err) => {
            return error_exit(
                stderr,
                format!("failed to connect to {}: {err}", socket_path.display()),
            );
        }
    };
    let writer = match stream.try_clone() {
        Ok(writer) => writer,
        Err(err) => return error_exit(stderr, err),
    };
    let mut conn = client::Connection::new(BufReader::new(stream), writer);

    if let Err(err) = conn.handshake() {
        return error_exit(stderr, err);
    }

    let name = commands::external_name(&parsed.subcommand);
    let state = match conn.query_state() {
        Ok(state) => state,
        Err(err) => return error_exit(stderr, err),
    };
    if state.destructive_commands.iter().any(|c| c == name)
        && let Err(message) = confirm::resolve(parsed.global.yes, stdin_is_tty, name, ask)
    {
        return error_exit(stderr, message);
    }

    // The issuer session id (from `HORIZON_SESSION_ID`) is carried as the
    // `"issuer"` wire key so the shell can start the new session where the
    // issuer is (a hosted session in the issuer's directory, a terminal in
    // the working directory of the issuer's process); there is no parent
    // relation, and an explicit split target wins over it. An empty string
    // is treated as absent -- it is not a valid session id.
    let issuer = env_session_id.as_deref().filter(|value| !value.is_empty());
    let request = commands::to_request(&parsed.subcommand, resolved_split.as_deref(), issuer);
    match conn.send_request(request) {
        Ok(body) => {
            output::render(&body, parsed.global.json, stdout);
            0
        }
        Err(err) => error_exit(stderr, err),
    }
}

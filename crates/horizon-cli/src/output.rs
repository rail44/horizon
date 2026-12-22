//! Renders a successful reply's [`EnvelopeBody`] to an output stream --
//! human-readable by default, or the raw contract payload under `--json`
//! (task spec: "`--json` で契約ペイロードをそのまま出す"). Takes `out:
//! &mut impl Write` rather than printing directly so tests can capture
//! output into a buffer instead of the process's real stdout.

use std::io::Write;

use horizon_control::contract::{ActivityEntry, EnvelopeBody, Extensions, Sessions, State};

pub fn render(body: &EnvelopeBody, json: bool, out: &mut impl Write) {
    if json {
        render_json(body, out);
        return;
    }
    match body {
        EnvelopeBody::Ok { session_id } => {
            if let Some(session_id) = session_id {
                let _ = writeln!(out, "OK {session_id}");
            } else {
                let _ = writeln!(out, "OK");
            }
        }
        EnvelopeBody::Answered { text } if text.is_empty() => {
            let _ = writeln!(out, "OK");
        }
        EnvelopeBody::Answered { text } => {
            let _ = writeln!(out, "{text}");
        }
        EnvelopeBody::Sessions(sessions) => render_sessions(sessions, out),
        EnvelopeBody::State(state) => render_state(state, out),
        EnvelopeBody::Extensions(extensions) => render_extensions(extensions, out),
        EnvelopeBody::Unknown { kind, payload } => {
            let _ = writeln!(out, "(unrecognized server response: kind={kind})");
            let _ = writeln!(out, "{payload}");
        }
        // `Connection::send_request` already folds `Error` into a returned
        // `Err`, and `Hello`/`Invoke`/`Query`/`HelloAck`/`Rejected`/`Error`
        // are otherwise not reply shapes a well-behaved server sends here --
        // rendered generically rather than treated as unreachable, since
        // nothing upstream of this function rules them out structurally.
        other => {
            let _ = writeln!(out, "{other:?}");
        }
    }
}

fn render_json(body: &EnvelopeBody, out: &mut impl Write) {
    match serde_json::to_string_pretty(body) {
        Ok(json) => {
            let _ = writeln!(out, "{json}");
        }
        Err(err) => {
            let _ = writeln!(out, "error: failed to render json: {err}");
        }
    }
}

fn render_sessions(sessions: &Sessions, out: &mut impl Write) {
    if sessions.sessions.is_empty() {
        let _ = writeln!(out, "(no sessions)");
        return;
    }
    for session in &sessions.sessions {
        let attached = if session.attached {
            "attached"
        } else {
            "detached"
        };
        let _ = write!(
            out,
            "{}  {}  {}  {}",
            session.session_id, session.kind, attached, session.title
        );
        if let Some(activity) = &session.activity {
            let _ = write!(out, "  {}", activity_column(activity));
        }
        let _ = writeln!(out);
    }
}

/// Each extension on a line: its name, where it is from, its file, and
/// whether it is disabled.
fn render_extensions(extensions: &Extensions, out: &mut impl Write) {
    if extensions.extensions.is_empty() {
        let _ = writeln!(out, "(no extensions)");
        return;
    }
    for extension in &extensions.extensions {
        let _ = writeln!(
            out,
            "{}  {}  {}{}",
            extension.name,
            extension.source,
            extension.file,
            if extension.enabled {
                ""
            } else {
                "  (disabled)"
            }
        );
    }
}

/// What a session is doing in one column: `<app>:<state>`, then in
/// brackets what it waits on its owner for, and then its words.
fn activity_column(activity: &ActivityEntry) -> String {
    let mut column = String::new();
    if let Some(app) = &activity.app {
        column.push_str(app);
        column.push(':');
    }
    column.push_str(&activity.state);
    if let Some(attention) = &activity.attention {
        column.push_str(&format!(" [{attention}]"));
    }
    if let Some(detail) = &activity.detail {
        column.push_str("  ");
        column.push_str(detail);
    }
    column
}

fn render_state(state: &State, out: &mut impl Write) {
    let _ = writeln!(out, "tab_count: {}", state.tab_count);
    let _ = writeln!(out, "visible_pane_count: {}", state.visible_pane_count);
    let _ = writeln!(out, "has_active_session: {}", state.has_active_session);
    let _ = writeln!(
        out,
        "detached_session_count: {}",
        state.detached_session_count
    );
    let _ = writeln!(out, "has_pending_approval: {}", state.has_pending_approval);
    let _ = writeln!(out, "has_turn_in_flight: {}", state.has_turn_in_flight);
    let destructive = if state.destructive_commands.is_empty() {
        "(none)".to_string()
    } else {
        state.destructive_commands.join(", ")
    };
    let _ = writeln!(out, "destructive_commands: {destructive}");
}

#[cfg(test)]
mod tests {
    use super::*;
    use horizon_control::contract::SessionEntry;

    fn rendered(body: &EnvelopeBody, json: bool) -> String {
        let mut buf = Vec::new();
        render(body, json, &mut buf);
        String::from_utf8(buf).unwrap()
    }

    #[test]
    fn extensions_render_one_to_a_line_with_where_each_is_from() {
        use horizon_control::contract::ExtensionEntry;
        let entry = |name: &str, source: &str, file: &str, enabled| ExtensionEntry {
            name: name.to_string(),
            source: source.to_string(),
            file: file.to_string(),
            enabled,
        };
        let body = EnvelopeBody::Extensions(Extensions {
            extensions: vec![
                entry("sessions", "temporary", "/work/sessions.wasm", true),
                entry("wiki", "own", "/app/wiki.wasm", false),
            ],
        });
        assert_eq!(
            rendered(&body, false),
            "sessions  temporary  /work/sessions.wasm\nwiki  own  /app/wiki.wasm  (disabled)\n"
        );
        let none = EnvelopeBody::Extensions(Extensions { extensions: vec![] });
        assert_eq!(rendered(&none, false), "(no extensions)\n");
    }

    #[test]
    fn ok_renders_as_ok() {
        assert_eq!(
            rendered(&EnvelopeBody::Ok { session_id: None }, false),
            "OK\n"
        );
    }

    #[test]
    fn ok_with_created_session_id_renders_id() {
        assert_eq!(
            rendered(
                &EnvelopeBody::Ok {
                    session_id: Some("s-1".to_string())
                },
                false
            ),
            "OK s-1\n"
        );
    }

    #[test]
    fn empty_sessions_renders_a_placeholder() {
        let body = EnvelopeBody::Sessions(Sessions { sessions: vec![] });
        assert_eq!(rendered(&body, false), "(no sessions)\n");
    }

    #[test]
    fn sessions_render_one_line_each() {
        let body = EnvelopeBody::Sessions(Sessions {
            sessions: vec![SessionEntry {
                session_id: "s-1".to_string(),
                kind: "agent".to_string(),
                attached: true,
                title: "agent: fix bug".to_string(),
                activity: None,
            }],
        });
        assert_eq!(
            rendered(&body, false),
            "s-1  agent  attached  agent: fix bug\n"
        );
    }

    #[test]
    fn a_session_says_what_it_is_doing_on_its_line() {
        let entry = |kind: &str, activity: ActivityEntry| SessionEntry {
            session_id: "s-2".to_string(),
            kind: kind.to_string(),
            attached: false,
            title: "notes".to_string(),
            activity: Some(activity),
        };
        let body = EnvelopeBody::Sessions(Sessions {
            sessions: vec![
                entry(
                    "terminal",
                    ActivityEntry {
                        state: "blocked".to_string(),
                        attention: Some("approval".to_string()),
                        seen: false,
                        since_ms: 0,
                        app: Some("claude-code".to_string()),
                        detail: Some("approve Bash: touch notes.txt".to_string()),
                    },
                ),
                entry(
                    "agent",
                    ActivityEntry {
                        state: "completed".to_string(),
                        attention: Some("unseen".to_string()),
                        seen: false,
                        since_ms: 0,
                        app: None,
                        detail: None,
                    },
                ),
                entry(
                    "agent",
                    ActivityEntry {
                        state: "running".to_string(),
                        attention: None,
                        seen: true,
                        since_ms: 0,
                        app: None,
                        detail: None,
                    },
                ),
            ],
        });
        assert_eq!(
            rendered(&body, false),
            "s-2  terminal  detached  notes  claude-code:blocked [approval]  approve Bash: touch notes.txt\n\
             s-2  agent  detached  notes  completed [unseen]\n\
             s-2  agent  detached  notes  running\n"
        );
    }

    #[test]
    fn state_renders_every_field() {
        let body = EnvelopeBody::State(State {
            tab_count: 2,
            visible_pane_count: 3,
            has_active_session: true,
            detached_session_count: 1,
            has_pending_approval: false,
            has_turn_in_flight: true,
            destructive_commands: vec!["terminate-session".to_string()],
        });
        let text = rendered(&body, false);
        assert!(text.contains("tab_count: 2"));
        assert!(text.contains("destructive_commands: terminate-session"));
    }

    #[test]
    fn state_with_no_destructive_commands_says_none() {
        let body = EnvelopeBody::State(State {
            tab_count: 0,
            visible_pane_count: 0,
            has_active_session: false,
            detached_session_count: 0,
            has_pending_approval: false,
            has_turn_in_flight: false,
            destructive_commands: vec![],
        });
        assert!(rendered(&body, false).contains("destructive_commands: (none)"));
    }

    #[test]
    fn json_mode_emits_the_kind_and_payload() {
        let body = EnvelopeBody::Sessions(Sessions { sessions: vec![] });
        let text = rendered(&body, true);
        assert!(text.contains("\"kind\": \"sessions\""));
        assert!(text.contains("\"sessions\": []"));
    }
}

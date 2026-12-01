use super::*;
use agent_client_protocol::schema::MaybeUndefined;
use horizon_agent::contract::{ApprovalKind, Message, OccurrenceId, ToolCallId, ToolCallRequest};

fn facts() -> SessionFacts {
    SessionFacts {
        provider_id: "builtin.agent.mock".into(),
        workspace_root: None,
    }
}

fn mapper() -> Mapper {
    let mut mapper = Mapper::new(facts());
    mapper.finish_replay();
    mapper
}

fn updates(mapper: &mut Mapper, events: &[Event]) -> Vec<v2::SessionUpdate> {
    events
        .iter()
        .flat_map(|event| mapper.map(&AgentWireEvent::Event(event.clone())))
        .filter_map(|outgoing| match outgoing {
            Outgoing::Update(update) => Some(*update),
            _ => None,
        })
        .collect()
}

fn committed(role: MessageRole, text: &str) -> Event {
    Event::MessageCommitted(Message {
        role,
        text: text.into(),
    })
}

fn tool_request(call: &str, occurrence: &str, tool_id: &str) -> ToolCallRequest {
    ToolCallRequest {
        call_id: ToolCallId(call.into()),
        tool_id: tool_id.into(),
        input: serde_json::json!({"command": "true"}).into(),
        occurrence_id: OccurrenceId(occurrence.into()),
    }
}

/// One whole turn for the user message `id`.
fn turn(id: &str) -> Vec<Event> {
    vec![
        committed(MessageRole::User, id),
        committed(MessageRole::Assistant, "done"),
        Event::TurnEnded(TurnEndReason::Completed),
    ]
}

/// The cursors announced, each with the user message it is before.
/// The user messages the cursors among `updates` stand before, each
/// cursor coming right before its message.
fn cursors(updates: &[v2::SessionUpdate]) -> Vec<String> {
    (updates.iter().enumerate())
        .filter_map(|(at, update)| match update {
            v2::SessionUpdate::CursorUpdate(cursor) => match &cursor.anchor {
                Some(v2::CursorAnchor::UserMessage(anchor)) => {
                    assert_eq!(anchor.position, v2::CursorAnchorPosition::Before);
                    std::assert_matches!(&updates[at + 1], v2::SessionUpdate::UserMessage(message)
                        if message.message_id == anchor.message_id);
                    Some(anchor.message_id.0.to_string())
                }
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// The ids of the user messages among `updates`, in order.
fn user_messages(updates: &[v2::SessionUpdate]) -> Vec<String> {
    (updates.iter())
        .filter_map(|update| match update {
            v2::SessionUpdate::UserMessage(message) => Some(message.message_id.0.to_string()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_cursor_comes_before_each_user_message_that_follows_a_settled_position() {
    let events: Vec<_> = [turn("a"), turn("b")].concat();
    let updates = updates(&mut mapper(), &events);
    assert_eq!(cursors(&updates), user_messages(&updates));
}

#[test]
fn a_message_that_steers_a_turn_gets_no_cursor() {
    let events = vec![
        committed(MessageRole::User, "a"),
        committed(MessageRole::User, "b"),
        committed(MessageRole::Assistant, "done"),
        Event::TurnEnded(TurnEndReason::Completed),
    ];
    let updates = updates(&mut mapper(), &events);
    assert_eq!(cursors(&updates), user_messages(&updates)[..1]);
}

#[test]
fn a_tool_call_has_its_tools_kind() {
    let updates = updates(
        &mut mapper(),
        &[Event::ToolCallRequested(tool_request(
            "call-1", "occ-1", "bash",
        ))],
    );
    let [v2::SessionUpdate::ToolCallUpdate(call)] = updates.as_slice() else {
        panic!("{updates:?}");
    };
    assert_eq!(call.kind, MaybeUndefined::Value(v2::ToolKind::Execute));
}

fn approval(occurrence: &str) -> Event {
    Event::ApprovalRequested(ApprovalRequest {
        call_id: ToolCallId("call-1".into()),
        occurrence_id: OccurrenceId(occurrence.into()),
        reason: "bash needs approval".into(),
        kind: ApprovalKind::Standard,
    })
}

/// A `task` child's approval, shown through the requester
/// (`docs/agent-subagent-design.md` decision 4), is asked for with its
/// child named -- after the bootstrap when it arrived during replay -- and
/// withdrawn once settled.
#[test]
fn a_task_childs_approval_is_asked_naming_the_child_and_withdrawn_when_settled() {
    let child = SessionId::new();
    let Event::ApprovalRequested(request) = approval("occ-child") else {
        unreachable!()
    };
    let mut replaying = Mapper::new(facts());
    assert!(
        replaying
            .map(&AgentWireEvent::TaskApproval {
                task_session_id: child,
                request: request.clone(),
            })
            .is_empty(),
        "nothing is asked while replaying"
    );
    let pending = replaying.finish_replay();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].task, Some(child));

    let mut mapper = mapper();
    let asked = mapper.map(&AgentWireEvent::TaskApproval {
        task_session_id: child,
        request,
    });
    std::assert_matches!(&asked[..], [Outgoing::AskPermission(ask)]
        if ask.task == Some(child) && ask.request.occurrence_id.0 == "occ-child");
    let settled = mapper.map(&AgentWireEvent::TaskApprovalSettled {
        task_session_id: child,
        occurrence_id: OccurrenceId("occ-child".into()),
    });
    std::assert_matches!(&settled[..], [Outgoing::ApprovalSettled(occurrence)]
        if occurrence == "occ-child");
}

#[test]
fn model_announcements_become_one_select_option() {
    let mut mapper = mapper();
    assert!(
        mapper
            .map(&AgentWireEvent::SessionModel("gpt-4o".into()))
            .len()
            == 1
    );
    let outgoing = mapper.map(&AgentWireEvent::SessionSelection(ModelSelection {
        provider: "openai".into(),
        model: "gpt-4o".into(),
    }));
    let [Outgoing::Update(update)] = &outgoing[..] else {
        panic!("expected one update, got {outgoing:?}");
    };
    let v2::SessionUpdate::ConfigOptionUpdate(update) = &**update else {
        panic!("expected a config option update, got {outgoing:?}");
    };
    assert_eq!(update.config_options.len(), 1);
    let option = &update.config_options[0];
    assert_eq!(&*option.config_id.0, acp::MODEL_CONFIG_ID);
    assert_eq!(
        option.category,
        Some(v2::SessionConfigOptionCategory::Model)
    );
    let v2::SessionConfigKind::Select(select) = &option.kind else {
        panic!("expected a select option");
    };
    assert_eq!(&*select.current_value.0, "openai/gpt-4o");
}

#[test]
fn a_task_childs_progress_is_its_subagent_state() {
    let mut mapper = mapper();
    let child = SessionId::new();
    let mut state_of = |state| {
        let outgoing = mapper.map(&AgentWireEvent::TaskProgress(
            horizon_agent::contract::TaskProgress {
                task_session_id: child,
                description: "map the module".into(),
                state,
            },
        ));
        let [Outgoing::Update(update)] = outgoing.as_slice() else {
            panic!("one update, got {outgoing:?}");
        };
        let v2::SessionUpdate::SubagentUpdate(subagent) = update.as_ref() else {
            panic!("a subagent update, got {update:?}");
        };
        assert_eq!(subagent.session_id, acp_session_id(child));
        assert_eq!(
            subagent.title,
            MaybeUndefined::Value("map the module".to_string())
        );
        subagent.state.clone()
    };
    use horizon_agent::contract::TaskProgressState;
    std::assert_matches!(
        state_of(TaskProgressState::Running),
        MaybeUndefined::Value(v2::StateUpdate::Running(_))
    );
    std::assert_matches!(
        state_of(TaskProgressState::WaitingForApproval),
        MaybeUndefined::Value(v2::StateUpdate::RequiresAction(_))
    );
    std::assert_matches!(
        state_of(TaskProgressState::Finished),
        MaybeUndefined::Value(v2::StateUpdate::Idle(_))
    );
}

fn notice(update: &v2::SessionUpdate) -> Option<(v2::NoticeSeverity, String)> {
    match update {
        v2::SessionUpdate::Notice(notice) => Some((notice.severity.clone(), notice.title.clone())),
        _ => None,
    }
}

/// A rate limit is a notice for now, left out of a replay; history
/// clearing is a compaction, replayed where it happened.
#[test]
fn a_rate_limit_is_a_warning_and_a_compaction_is_completed() {
    let events = [
        Event::ProviderRateLimited(horizon_agent::contract::ProviderRateLimited {
            status: Some(429),
            attempt: 2,
            backoff_ms: 1500,
            retry_after_ms: None,
            timed_out: false,
        }),
        Event::HistoryCleared(horizon_agent::contract::HistoryCleared {
            cleared_occurrence_ids: vec![OccurrenceId("a".into()), OccurrenceId("b".into())],
            recovered_chars: 4096,
        }),
    ];
    let live = updates(&mut mapper(), &events);
    assert_eq!(
        notice(&live[0]),
        Some((
            v2::NoticeSeverity::Warning,
            "Provider rate limited (HTTP 429)".to_string()
        ))
    );
    let v2::SessionUpdate::CompactionUpdate(compaction) = &live[1] else {
        panic!("a compaction, got {:?}", live[1]);
    };
    assert_eq!(
        compaction.status,
        MaybeUndefined::Value(v2::CompactionStatus::Completed)
    );
}

/// The model option groups the catalog's models by provider, with the
/// current model among them even when its provider did not list it.
#[test]
fn the_model_option_groups_the_catalog_with_the_current_model() {
    let catalog = [
        ModelGroup {
            provider: "openai".into(),
            models: vec!["gpt-4o".into(), "o3".into()],
        },
        ModelGroup {
            provider: "local".into(),
            models: vec!["llama".into()],
        },
    ];
    let groups = |option: &v2::SessionConfigOption| -> Vec<(String, Vec<String>)> {
        let v2::SessionConfigKind::Select(select) = &option.kind else {
            panic!("a select");
        };
        let v2::SessionConfigSelectOptions::Grouped(groups) = &select.options else {
            panic!("grouped, got {:?}", select.options);
        };
        (groups.iter())
            .map(|group| {
                let values = (group.options.iter())
                    .map(|o| o.value.0.to_string())
                    .collect();
                (group.name.clone(), values)
            })
            .collect()
    };
    let id = acp::encode_model_option_id;
    assert_eq!(
        groups(&model_option(&catalog, "openai", "gpt-5")),
        [
            (
                "openai".to_string(),
                vec![
                    id("openai", "gpt-4o"),
                    id("openai", "o3"),
                    id("openai", "gpt-5")
                ]
            ),
            ("local".to_string(), vec![id("local", "llama")]),
        ]
    );
    assert_eq!(
        groups(&model_option(&catalog, "other", "m")).last(),
        Some(&("other".to_string(), vec![id("other", "m")]))
    );
}

/// A failed turn's errors are its stop reason, as an internal error.
#[test]
fn a_failed_turns_errors_are_its_stop_reason_as_an_internal_error() {
    let failed = updates(
        &mut mapper(),
        &[
            Event::StateChanged(SessionState::Running),
            Event::Error(horizon_agent::contract::Error {
                message: "provider unreachable".into(),
            }),
            Event::TurnEnded(TurnEndReason::Failed),
            Event::StateChanged(SessionState::WaitingForUser),
        ],
    );
    let stop = v2::ErrorStopReason::new().error(v2::Error::new(-32603, "provider unreachable"));
    assert_eq!(
        failed.last(),
        Some(&v2::SessionUpdate::StateUpdate(v2::StateUpdate::Idle(
            v2::IdleStateUpdate::new().stop_reason(v2::StopReason::Error(stop))
        )))
    );
}

/// Reasoning on either side of a tool call is two thoughts.
#[test]
fn a_tool_call_parts_the_thoughts_around_it() {
    let reasoning = |text: &str| {
        Event::ReasoningDelta(horizon_agent::contract::MessageDelta {
            role: MessageRole::Assistant,
            text: text.into(),
        })
    };
    let updates = updates(
        &mut mapper(),
        &[
            reasoning("before"),
            Event::ToolCallRequested(tool_request("call-1", "occ-1", "bash")),
            reasoning("after"),
        ],
    );
    let thoughts: Vec<_> = (updates.iter())
        .filter_map(|update| match update {
            v2::SessionUpdate::AgentThoughtChunk(chunk) => Some(chunk.message_id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(thoughts.len(), 2);
    assert_ne!(thoughts[0], thoughts[1]);
}

use agent_client_protocol::schema::MaybeUndefined;
use agent_client_protocol::v2::schema as v2;
use serde_json::json;

use super::*;

fn apply(model: &mut AgentModel, update: v2::SessionUpdate) {
    model.apply(AgentEvent::Update(Box::new(update)));
}

fn agent_chunk(id: &str, text: &str) -> v2::SessionUpdate {
    v2::SessionUpdate::AgentMessageChunk(v2::ContentChunk::new(text.into(), id))
}

fn user_message(id: &str, text: &str) -> v2::SessionUpdate {
    v2::SessionUpdate::UserMessage(v2::UserMessage::new(id).content(vec![text.into()]))
}

fn running() -> v2::SessionUpdate {
    v2::SessionUpdate::StateUpdate(v2::StateUpdate::Running(v2::RunningStateUpdate::new()))
}

fn requires_action() -> v2::SessionUpdate {
    v2::SessionUpdate::StateUpdate(v2::StateUpdate::RequiresAction(
        v2::RequiresActionStateUpdate::new(),
    ))
}

fn idle(reason: Option<v2::StopReason>) -> v2::SessionUpdate {
    let mut idle = v2::IdleStateUpdate::new();
    idle.stop_reason = reason;
    v2::SessionUpdate::StateUpdate(v2::StateUpdate::Idle(idle))
}

fn tool_update(
    occurrence: &str,
    status: Option<v2::ToolCallStatus>,
    name: Option<&str>,
) -> v2::ToolCallUpdate {
    let mut update = v2::ToolCallUpdate::new(occurrence);
    if let Some(status) = status {
        update.status = MaybeUndefined::Value(status);
    }
    if let Some(name) = name {
        update.name = MaybeUndefined::Value(name.to_string());
    }
    update
}

fn permission(occurrence: &str) -> Permission {
    Permission::from_request(
        &permission_request(occurrence),
        &v2::SessionId::new("session"),
    )
    .expect("the request names its tool call")
}

/// The event of a permission request for `occurrence`.
fn requested(occurrence: &str) -> AgentEvent {
    AgentEvent::PermissionRequested(
        permission(occurrence),
        Box::new(permission_request(occurrence)),
    )
}

fn permission_request(occurrence: &str) -> v2::RequestPermissionRequest {
    v2::RequestPermissionRequest::new(
        "session",
        "Run bash",
        vec![
            v2::PermissionOption::new("approve", "Approve", v2::PermissionOptionKind::AllowOnce),
            v2::PermissionOption::new("deny", "Deny", v2::PermissionOptionKind::RejectOnce),
        ],
    )
    .subject(v2::RequestPermissionSubject::ToolCall(Box::new(
        v2::ToolCallPermissionSubject::new(v2::ToolCallUpdate::new(occurrence)),
    )))
}

fn identity(occurrence: &str) -> ToolCallIdentity {
    ToolCallIdentity {
        occurrence_id: occurrence.into(),
    }
}

fn texts(model: &AgentModel) -> Vec<(MessageRole, String)> {
    model
        .frame
        .items
        .iter()
        .filter_map(|item| match item {
            AgentFrameItem::Message(message) => Some((message.role, message.text.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn chunks_append_per_message_id_and_a_snapshot_replaces() {
    let mut model = AgentModel::default();
    apply(&mut model, user_message("u1", "hello"));
    apply(&mut model, agent_chunk("a1", "Hi "));
    apply(&mut model, agent_chunk("a1", "there"));
    apply(&mut model, agent_chunk("a2", "second"));
    assert_eq!(
        texts(&model),
        [
            (MessageRole::User, "hello".to_string()),
            (MessageRole::Assistant, "Hi there".to_string()),
            (MessageRole::Assistant, "second".to_string()),
        ]
    );

    apply(
        &mut model,
        v2::SessionUpdate::AgentMessage(v2::AgentMessage::new("a1").content(vec!["Hello!".into()])),
    );
    // A metadata-only patch keeps the content; `null` clears it.
    apply(
        &mut model,
        v2::SessionUpdate::AgentMessage(v2::AgentMessage::new("a2")),
    );
    assert_eq!(texts(&model)[1].1, "Hello!");
    assert_eq!(texts(&model)[2].1, "second");
    apply(
        &mut model,
        v2::SessionUpdate::AgentMessage(v2::AgentMessage::new("a2").content(MaybeUndefined::Null)),
    );
    assert_eq!(texts(&model)[2].1, "");
    assert_eq!(model.frame.items.len(), 3, "patches never add items");
}

#[test]
fn replaying_the_same_snapshot_is_idempotent() {
    let mut model = AgentModel::default();
    for _ in 0..2 {
        apply(&mut model, user_message("u1", "hello"));
        apply(
            &mut model,
            v2::SessionUpdate::AgentMessage(v2::AgentMessage::new("a1").content(vec!["hi".into()])),
        );
    }
    assert_eq!(model.frame.items.len(), 2);
}

#[test]
fn thoughts_fold_by_message_id() {
    let mut model = AgentModel::default();
    apply(
        &mut model,
        v2::SessionUpdate::AgentThoughtChunk(v2::ContentChunk::new("hmm ".into(), "r1")),
    );
    apply(
        &mut model,
        v2::SessionUpdate::AgentThoughtChunk(v2::ContentChunk::new("ok".into(), "r1")),
    );
    std::assert_matches!(
        model.frame.items.as_slice(),
        [AgentFrameItem::Thought(Thought { text, .. })] if text == "hmm ok");
}

#[test]
fn a_tool_call_upserts_by_occurrence_id_through_its_lifecycle() {
    let mut model = AgentModel::default();
    let mut request = tool_update("occ-1", Some(v2::ToolCallStatus::Pending), Some("bash"));
    request.raw_input = MaybeUndefined::Value(json!({"command": "echo hi"}));
    apply(&mut model, v2::SessionUpdate::ToolCallUpdate(request));
    let views = build_tool_call_views(&model.frame.items);
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].identity(), identity("occ-1"));
    assert_eq!(views[0].title, "bash");
    assert!(!views[0].finished());

    apply(
        &mut model,
        v2::SessionUpdate::ToolCallUpdate(tool_update(
            "occ-1",
            Some(v2::ToolCallStatus::InProgress),
            None,
        )),
    );
    apply(&mut model, running());
    assert_eq!(model.frame.state(), Some(SessionState::ToolRunning));

    let mut finished = tool_update("occ-1", Some(v2::ToolCallStatus::Completed), Some("bash"));
    finished.raw_output = MaybeUndefined::Value(json!({
        "exit_code": 0, "output": "hi", "termination": "exited",
        "output_file": null, "truncated": false
    }));
    apply(&mut model, v2::SessionUpdate::ToolCallUpdate(finished));
    assert_eq!(model.frame.items.len(), 1, "one item per occurrence");
    let views = build_tool_call_views(&model.frame.items);
    assert!(views[0].is_success());
    assert_eq!(views[0].result_index, Some(0));
    assert_eq!(model.frame.state(), Some(SessionState::Running));

    // A retry is its own occurrence.
    apply(
        &mut model,
        v2::SessionUpdate::ToolCallUpdate(tool_update(
            "occ-2",
            Some(v2::ToolCallStatus::Pending),
            Some("bash"),
        )),
    );
    let views = build_tool_call_views(&model.frame.items);
    assert_eq!(views.len(), 2);
    assert_eq!(views[1].identity(), identity("occ-2"));
}

#[test]
fn the_status_settles_the_outcome() {
    let mut model = AgentModel::default();
    apply(
        &mut model,
        v2::SessionUpdate::ToolCallUpdate(tool_update(
            "occ-1",
            Some(v2::ToolCallStatus::Cancelled),
            Some("fs_read"),
        )),
    );
    let views = build_tool_call_views(&model.frame.items);
    assert_eq!(views[0].outcome, Some(ToolOutcome::Cancelled));
}

#[test]
fn pending_approvals_are_the_unanswered_permission_requests_of_the_open_turn() {
    let mut model = AgentModel::default();
    apply(
        &mut model,
        v2::SessionUpdate::ToolCallUpdate(tool_update(
            "occ-1",
            Some(v2::ToolCallStatus::Pending),
            Some("bash"),
        )),
    );
    model.apply(requested("occ-1"));
    model.apply(requested("occ-2"));
    apply(&mut model, requires_action());
    assert_eq!(model.frame.state(), Some(SessionState::WaitingForApproval));
    assert_eq!(
        actionable_pending_approval_identities_in(&model.frame.items),
        [identity("occ-1"), identity("occ-2")]
    );

    // A re-sent request for the same occurrence does not duplicate it.
    model.apply(requested("occ-1"));
    assert_eq!(
        actionable_pending_approval_identities_in(&model.frame.items).len(),
        2
    );

    model.apply(AgentEvent::PermissionResolved {
        identity: identity("occ-1"),
        decision: PermissionDecision::Approved,
    });
    assert_eq!(
        actionable_pending_approval_identities_in(&model.frame.items),
        [identity("occ-2")]
    );

    // A turn that ended leaves nothing actionable behind it.
    apply(&mut model, idle(Some(v2::StopReason::Cancelled)));
    assert!(actionable_pending_approval_identities_in(&model.frame.items).is_empty());
}

#[test]
fn status_follows_state_updates_and_retains_the_stop_result() {
    let mut model = AgentModel::default();
    assert_eq!(model.frame.status(), None);
    apply(&mut model, idle(None));
    assert_eq!(model.frame.status(), Some(SessionStatus::Starting));
    assert!(
        model.frame.items.is_empty(),
        "idle without a reason ends no turn"
    );
    apply(&mut model, user_message("u1", "hello"));
    apply(&mut model, idle(None));
    assert_eq!(model.frame.status(), Some(SessionStatus::WaitingForInput));

    for (reason, expected) in [
        (v2::StopReason::EndTurn, SessionStatus::Completed),
        (v2::StopReason::Cancelled, SessionStatus::Cancelled),
        (v2::StopReason::MaxTurnRequests, SessionStatus::Paused),
        (
            v2::StopReason::Error(v2::ErrorStopReason::new()),
            SessionStatus::Failed,
        ),
    ] {
        apply(&mut model, running());
        assert_eq!(model.frame.status(), Some(SessionStatus::Running));
        apply(&mut model, idle(Some(reason)));
        assert_eq!(model.frame.status(), Some(expected));
    }
    apply(&mut model, requires_action());
    assert_eq!(
        model.frame.status(),
        Some(SessionStatus::WaitingForApproval)
    );

    model.apply(AgentEvent::Ended);
    assert_eq!(model.frame.status(), Some(SessionStatus::Terminated));
}

#[test]
fn the_settled_revision_moves_only_when_an_ended_turns_item_changes() {
    let mut model = AgentModel::default();
    apply(&mut model, user_message("u1", "ask"));
    apply(&mut model, running());
    apply(&mut model, agent_chunk("a1", "answer"));
    apply(
        &mut model,
        v2::SessionUpdate::ToolCallUpdate(tool_update(
            "occ-1",
            Some(v2::ToolCallStatus::Completed),
            Some("bash"),
        )),
    );
    apply(&mut model, idle(Some(v2::StopReason::EndTurn)));
    let settled = model.frame.settled_revision;

    // The next turn grows freely.
    apply(&mut model, user_message("u2", "more"));
    apply(&mut model, running());
    apply(&mut model, agent_chunk("a2", "sec"));
    apply(&mut model, agent_chunk("a2", "ond"));
    model.apply(requested("occ-2"));
    model.apply(AgentEvent::PermissionResolved {
        identity: identity("occ-2"),
        decision: PermissionDecision::Approved,
    });
    assert_eq!(model.frame.settled_revision, settled);

    // A change to the ended turn's tool call (a compaction clearing its
    // output, say) moves it.
    let mut cleared = tool_update("occ-1", None, None);
    cleared.raw_output = MaybeUndefined::Null;
    apply(&mut model, v2::SessionUpdate::ToolCallUpdate(cleared));
    assert_eq!(model.frame.settled_revision, settled + 1);

    // So does a chunk appended to the ended turn's message.
    apply(&mut model, agent_chunk("a1", "!"));
    assert_eq!(model.frame.settled_revision, settled + 2);

    // Starting over moves it past everything before.
    model.restart();
    assert!(model.frame.items.is_empty());
    assert_eq!(model.frame.settled_revision, settled + 3);
}

/// The model is read from the option of the `model` category, whatever its
/// id: its groups, its entries' names and value ids, and the current one.
#[test]
fn the_model_option_sets_the_selection_and_the_choices() {
    let mut model = AgentModel::default();
    let group = |name: &str, entries: &[(&str, &str)]| {
        v2::SessionConfigSelectGroup::new(
            name,
            name,
            (entries.iter())
                .map(|(value, name)| v2::SessionConfigSelectOption::new(*value, *name))
                .collect::<Vec<_>>(),
        )
    };
    let option = v2::SessionConfigOption::select(
        "llm",
        "Model",
        "id-2",
        vec![
            group("Fast", &[("id-1", "small")]),
            group("Deep", &[("id-2", "large"), ("id-3", "larger")]),
        ],
    )
    .category(v2::SessionConfigOptionCategory::Model);
    apply(
        &mut model,
        v2::SessionUpdate::ConfigOptionUpdate(v2::ConfigOptionUpdate::new(vec![option])),
    );
    assert_eq!(
        model.selection,
        Some(ModelSelection {
            model: "large".into(),
        })
    );
    assert_eq!(model.models.config_id, "llm");
    let named: Vec<(&str, Vec<&str>)> = (model.models.groups.iter())
        .map(|group| {
            let entries = group.entries.iter().map(|entry| entry.name.as_str());
            (group.name.as_str(), entries.collect())
        })
        .collect();
    assert_eq!(
        named,
        [("Fast", vec!["small"]), ("Deep", vec!["large", "larger"])]
    );
    let (group, entry) = model.models.current().expect("the current entry");
    assert_eq!((group, entry.value.as_str()), ("Deep", "id-2"));

    // An option of no category is not the model.
    let other = v2::SessionConfigOption::select(
        "model",
        "Model",
        "x",
        vec![v2::SessionConfigSelectOption::new("x", "x")],
    );
    let mut model = AgentModel::default();
    apply(
        &mut model,
        v2::SessionUpdate::ConfigOptionUpdate(v2::ConfigOptionUpdate::new(vec![other])),
    );
    assert_eq!(model.selection, None);
}

#[test]
fn the_effort_option_sets_the_effort_and_its_absence_clears_it() {
    let mut model = AgentModel::default();
    let entries = ["low", "high"]
        .map(|level| v2::SessionConfigSelectOption::new(level, level))
        .to_vec();
    let option = v2::SessionConfigOption::select("effort", "Effort", "high", entries)
        .category(v2::SessionConfigOptionCategory::ThoughtLevel);
    apply(
        &mut model,
        v2::SessionUpdate::ConfigOptionUpdate(v2::ConfigOptionUpdate::new(vec![option])),
    );
    assert_eq!(
        model.effort,
        Some(EffortSelection {
            config_id: "effort".into(),
            current: choice("high"),
            choices: vec![choice("low"), choice("high")],
        })
    );
    // A model that takes no effort comes without the option.
    apply(
        &mut model,
        v2::SessionUpdate::ConfigOptionUpdate(v2::ConfigOptionUpdate::new(vec![])),
    );
    assert_eq!(model.effort, None);
}

fn subagent(id: &str, state: Option<v2::StateUpdate>, title: Option<&str>) -> v2::SessionUpdate {
    let mut update = v2::SubagentUpdate::new(id.to_string());
    if let Some(state) = state {
        update = update.state(state);
    }
    if let Some(title) = title {
        update = update.title(title.to_string());
    }
    v2::SessionUpdate::SubagentUpdate(update)
}

fn at_work() -> Option<v2::StateUpdate> {
    Some(v2::StateUpdate::Running(v2::RunningStateUpdate::new()))
}

#[test]
fn subagents_at_work_are_kept_in_first_seen_order_and_idle_ones_retire() {
    let mut model = AgentModel::default();
    apply(
        &mut model,
        subagent("first", at_work(), Some("investigate")),
    );
    apply(&mut model, subagent("second", at_work(), Some("map")));
    apply(
        &mut model,
        subagent(
            "first",
            Some(v2::StateUpdate::RequiresAction(
                v2::RequiresActionStateUpdate::new(),
            )),
            None,
        ),
    );
    let rows: Vec<_> = model
        .subagents
        .iter()
        .map(|row| (row.session_id.as_str(), row.title.as_deref(), row.waiting))
        .collect();
    assert_eq!(
        rows,
        [
            ("first", Some("investigate"), true),
            ("second", Some("map"), false)
        ]
    );
    apply(
        &mut model,
        subagent(
            "first",
            Some(v2::StateUpdate::Idle(v2::IdleStateUpdate::new())),
            None,
        ),
    );
    assert_eq!(model.subagents.len(), 1);
    assert_eq!(model.subagents[0].session_id, "second");
    // A title alone does not bring a retired one back.
    apply(&mut model, subagent("first", None, Some("again")));
    assert_eq!(model.subagents.len(), 1);
}

#[test]
fn a_frame_says_in_a_line_what_its_session_does_or_asks() {
    let mut model = AgentModel::default();
    assert_eq!(model.frame.words(), None);
    apply(&mut model, user_message("u1", "build it"));
    apply(&mut model, running());
    assert_eq!(model.frame.status(), Some(SessionStatus::Running));
    assert_eq!(model.frame.words(), None);

    // A tool that runs: the tool, and what it is run on.
    let mut update = tool_update("occ-1", Some(v2::ToolCallStatus::InProgress), Some("bash"));
    update.raw_input = MaybeUndefined::Value(json!({"command": "cargo build\n--workspace"}));
    apply(&mut model, v2::SessionUpdate::ToolCallUpdate(update));
    assert_eq!(model.frame.status(), Some(SessionStatus::ToolRunning));
    assert_eq!(model.frame.words().as_deref(), Some("bash: cargo build"));

    // A permission it waits for: what the request says.
    model.apply(requested("occ-1"));
    apply(&mut model, requires_action());
    assert_eq!(model.frame.words().as_deref(), Some("Run bash"));

    // A turn that ended: how the answer begins.
    model.apply(AgentEvent::PermissionResolved {
        identity: identity("occ-1"),
        decision: PermissionDecision::Approved,
    });
    apply(
        &mut model,
        v2::SessionUpdate::ToolCallUpdate(tool_update(
            "occ-1",
            Some(v2::ToolCallStatus::Completed),
            None,
        )),
    );
    apply(
        &mut model,
        agent_chunk("a1", "\nBuilt.\nNothing else to do."),
    );
    apply(&mut model, idle(Some(v2::StopReason::EndTurn)));
    assert_eq!(model.frame.status(), Some(SessionStatus::Completed));
    assert_eq!(model.frame.words().as_deref(), Some("Built."));
}

/// A notice and a compaction are lines where they arrive; a failed turn's
/// error is a line before its end.
#[test]
fn notices_compactions_and_a_failed_turns_error_are_lines() {
    let mut model = AgentModel::default();
    apply(&mut model, running());
    apply(
        &mut model,
        v2::SessionUpdate::Notice(
            v2::Notice::new(v2::NoticeSeverity::Warning, "Provider rate limited")
                .description("attempt 2".to_string()),
        ),
    );
    apply(
        &mut model,
        v2::SessionUpdate::CompactionUpdate(
            v2::CompactionUpdate::new("c1")
                .status(v2::CompactionStatus::Completed)
                .summary(vec!["2 tool outputs".into()]),
        ),
    );
    apply(
        &mut model,
        v2::SessionUpdate::Notice(v2::Notice::new(v2::NoticeSeverity::Error, "a child failed")),
    );
    let stop = v2::ErrorStopReason::new().error(v2::Error::new(-32603, "provider unreachable"));
    apply(&mut model, idle(Some(v2::StopReason::Error(stop))));
    let items = &model.frame.items;
    std::assert_matches!(&items[0], AgentFrameItem::Notice(Notice { warning: true, text })
        if text == "Provider rate limited (attempt 2)");
    std::assert_matches!(&items[1], AgentFrameItem::Compaction(Compaction { summary, .. })
        if summary == "2 tool outputs");
    std::assert_matches!(&items[2], AgentFrameItem::Error(text) if text == "a child failed");
    std::assert_matches!(&items[3], AgentFrameItem::Error(text) if text == "provider unreachable");
    std::assert_matches!(
        &items[4],
        AgentFrameItem::TurnEnded {
            reason: TurnEndReason::Failed,
            ..
        }
    );
}

/// A call that failed after its approval was denied reads as denied.
#[test]
fn a_failed_call_whose_approval_was_denied_reads_as_denied() {
    let mut model = AgentModel::default();
    apply(
        &mut model,
        v2::SessionUpdate::ToolCallUpdate(tool_update(
            "occ-1",
            Some(v2::ToolCallStatus::Pending),
            Some("bash"),
        )),
    );
    model.apply(requested("occ-1"));
    model.apply(AgentEvent::PermissionResolved {
        identity: identity("occ-1"),
        decision: PermissionDecision::Denied,
    });
    apply(
        &mut model,
        v2::SessionUpdate::ToolCallUpdate(tool_update(
            "occ-1",
            Some(v2::ToolCallStatus::Failed),
            None,
        )),
    );
    let views = build_tool_call_views(&model.frame.items);
    assert_eq!(views[0].outcome, Some(ToolOutcome::Denied));
}

fn choice(word: &str) -> Choice {
    Choice {
        value: word.into(),
        name: word.into(),
    }
}

/// The title the agent gives the session is kept, and one cleared goes.
#[test]
fn the_agents_title_is_kept() {
    let mut model = AgentModel::default();
    let info = |title: Option<&str>| {
        v2::SessionUpdate::SessionInfoUpdate(
            v2::SessionInfoUpdate::new().title(title.map(str::to_string)),
        )
    };
    apply(
        &mut model,
        v2::SessionUpdate::SessionInfoUpdate(v2::SessionInfoUpdate::new()),
    );
    assert_eq!(model.title, None);
    apply(&mut model, info(Some("Fix the build")));
    assert_eq!(model.title.as_deref(), Some("Fix the build"));
    apply(&mut model, info(None));
    assert_eq!(model.title, None);
}

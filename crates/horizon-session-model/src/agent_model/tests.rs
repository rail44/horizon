use agent_client_protocol_schema::MaybeUndefined;
use agent_client_protocol_schema::v2;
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
        &serde_json::Value::Null,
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

/// A tool call is titled by its name until it is given a title.
#[test]
fn a_tool_call_is_titled_by_its_name_until_it_is_given_one() {
    let mut model = AgentModel::default();
    let request = tool_update("occ-1", Some(v2::ToolCallStatus::Pending), Some("bash"));
    apply(&mut model, v2::SessionUpdate::ToolCallUpdate(request));
    let views = build_tool_call_views(&model.frame.items);
    assert_eq!(views[0].title, "bash");
    assert!(!views[0].finished());

    let finished = tool_update("occ-1", Some(v2::ToolCallStatus::Completed), None);
    apply(&mut model, v2::SessionUpdate::ToolCallUpdate(finished));
    assert!(build_tool_call_views(&model.frame.items)[0].is_success());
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
    assert_eq!(
        actionable_pending_approval_identities_in(&model.frame.items),
        [identity("occ-1"), identity("occ-2")]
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

#[test]
fn the_other_options_are_kept_whole_beside_the_model_and_the_effort() {
    let mut model = AgentModel::default();
    let entries = ["ask", "auto"]
        .map(|mode| v2::SessionConfigSelectOption::new(mode, mode))
        .to_vec();
    let options = vec![
        v2::SessionConfigOption::select(
            "model",
            "Model",
            "m",
            vec![v2::SessionConfigSelectOption::new("m", "m")],
        )
        .category(v2::SessionConfigOptionCategory::Model),
        v2::SessionConfigOption::select("mode", "Approval", "auto", entries)
            .category(v2::SessionConfigOptionCategory::Mode),
        v2::SessionConfigOption::boolean("continuation", "Continue the turn", true)
            .description("Go on when the reply announces a step".to_string()),
    ];
    apply(
        &mut model,
        v2::SessionUpdate::ConfigOptionUpdate(v2::ConfigOptionUpdate::new(options)),
    );
    assert_eq!(
        model.options,
        [
            OtherOption {
                config_id: "mode".into(),
                name: "Approval".into(),
                description: None,
                value: OptionValue::Select {
                    current: choice("auto"),
                    choices: vec![choice("ask"), choice("auto")],
                },
            },
            OtherOption {
                config_id: "continuation".into(),
                name: "Continue the turn".into(),
                description: Some("Go on when the reply announces a step".into()),
                value: OptionValue::Boolean(true),
            },
        ]
    );
    apply(
        &mut model,
        v2::SessionUpdate::ConfigOptionUpdate(v2::ConfigOptionUpdate::new(vec![])),
    );
    assert!(model.options.is_empty());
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
    assert_eq!(model.frame.words(), None);

    // A tool that runs: the tool, and what it is run on.
    let mut update = tool_update("occ-1", Some(v2::ToolCallStatus::InProgress), Some("bash"));
    update.raw_input = MaybeUndefined::Value(json!({"command": "cargo build\n--workspace"}));
    apply(&mut model, v2::SessionUpdate::ToolCallUpdate(update));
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
    assert_eq!(model.frame.words().as_deref(), Some("Built."));

    // A turn that failed: why the last one did, not how an answer begins.
    let failed = |message: &str| {
        idle(Some(v2::StopReason::Error(
            v2::ErrorStopReason::new().error(v2::Error::new(-32603, message)),
        )))
    };
    apply(&mut model, running());
    apply(&mut model, failed("timed out"));
    apply(&mut model, running());
    apply(&mut model, agent_chunk("a2", "Trying again."));
    apply(&mut model, failed("\nrate limited\nretry in 5 s"));
    assert_eq!(model.frame.words().as_deref(), Some("rate limited"));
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

/// An update as the agent sends it on the wire.
fn wire(update: serde_json::Value) -> v2::SessionUpdate {
    serde_json::from_value(update).unwrap()
}

#[test]
fn a_terminal_is_shown_while_a_state_lists_it_and_can_be_stopped_until_it_exits() {
    let mut model = AgentModel::default();
    apply(
        &mut model,
        wire(json!({
            "sessionUpdate": "terminal_update", "terminalId": "job_1",
            "command": "npm run dev", "cwd": "/work", "capabilities": { "cancel": {} },
        })),
    );
    // Announced, not yet listed.
    assert!(model.background.is_empty());
    apply(
        &mut model,
        wire(json!({
            "sessionUpdate": "state_update", "state": "idle", "stopReason": "end_turn",
            "background": [{ "type": "terminal", "terminalId": "job_1" }],
        })),
    );
    assert_eq!(model.background, ["job_1"]);
    let terminal = &model.terminals[0];
    assert_eq!(terminal.command.as_deref(), Some("npm run dev"));
    assert!(terminal.cancellable);

    // A state without the list leaves it.
    apply(&mut model, running());
    assert_eq!(model.background, ["job_1"]);

    apply(
        &mut model,
        wire(json!({
            "sessionUpdate": "terminal_update", "terminalId": "job_1",
            "exitStatus": { "exitCode": 0, "signal": null }, "capabilities": null,
        })),
    );
    assert!(!model.terminals[0].cancellable);
    apply(
        &mut model,
        wire(json!({ "sessionUpdate": "state_update", "state": "idle", "background": [] })),
    );
    assert!(model.background.is_empty());
    assert!(model.terminals.is_empty());
}

#[test]
fn a_subagent_can_be_stopped_while_its_update_says_so() {
    let mut model = AgentModel::default();
    apply(
        &mut model,
        wire(json!({
            "sessionUpdate": "subagent_update", "sessionId": "child-1", "title": "slow",
            "state": { "state": "running" }, "capabilities": { "cancel": {} },
        })),
    );
    assert!(model.subagents[0].cancellable);
    // An update that leaves the capabilities keeps them.
    apply(&mut model, subagent("child-1", at_work(), None));
    assert!(model.subagents[0].cancellable);
    apply(
        &mut model,
        wire(json!({
            "sessionUpdate": "subagent_update", "sessionId": "child-1",
            "state": { "state": "running" }, "capabilities": null,
        })),
    );
    assert!(!model.subagents[0].cancellable);
}

#[test]
fn the_commands_offered_are_the_last_list_the_agent_gave() {
    let commands = |names: &[&str]| {
        v2::SessionUpdate::AvailableCommandsUpdate(v2::AvailableCommandsUpdate::new(
            (names.iter())
                .map(|name| v2::AvailableCommand::Command(v2::Command::new(*name, "does it")))
                .collect(),
        ))
    };
    let names = |model: &AgentModel| {
        (model.commands.iter())
            .map(|command| command.name.clone())
            .collect::<Vec<_>>()
    };
    let mut model = AgentModel::default();
    apply(&mut model, commands(&["review", "plan"]));
    assert_eq!(names(&model), ["review", "plan"]);
    assert_eq!(model.commands[0].description, "does it");
    apply(&mut model, commands(&["explain"]));
    assert_eq!(names(&model), ["explain"]);
    apply(&mut model, commands(&[]));
    assert!(model.commands.is_empty());
}

/// What a user's message carries besides its text is kept apart from
/// the text, in its order: a file linked or embedded by its name, an
/// image by its bytes; whether the message comes whole or in chunks. What
/// this client does not draw stays a line of what it is.
#[test]
fn a_users_message_keeps_the_files_and_images_it_carries_apart_from_its_text() {
    let carried = |model: &AgentModel| {
        let AgentFrameItem::Message(message) = &model.frame.items[0] else {
            panic!("a message");
        };
        let names: Vec<_> = (message.attachments.iter())
            .map(|attached| {
                (
                    attached.name.clone(),
                    attached.image.as_deref().map(str::to_string),
                )
            })
            .collect();
        (message.text.clone(), names)
    };
    let blocks = json!([
        { "type": "text", "text": "Look: " },
        { "type": "resource_link", "name": "plan.md", "uri": "file:///w/plan.md" },
        { "type": "resource", "resource": { "uri": "file:///w/src/notes%20a.txt", "text": "N" } },
        { "type": "image", "data": "AAAA", "mimeType": "image/png" },
        { "type": "audio", "data": "", "mimeType": "audio/wav" },
    ]);
    let expected = (
        "Look: \n[audio: audio/wav]\n".to_string(),
        vec![
            ("plan.md".to_string(), None),
            ("notes a.txt".to_string(), None),
            (
                "image".to_string(),
                Some("data:image/png;base64,AAAA".to_string()),
            ),
        ],
    );
    let mut whole = AgentModel::default();
    apply(
        &mut whole,
        wire(json!({ "sessionUpdate": "user_message", "messageId": "m", "content": blocks })),
    );
    assert_eq!(carried(&whole), expected);
    let mut chunked = AgentModel::default();
    for block in blocks.as_array().unwrap() {
        apply(
            &mut chunked,
            wire(json!({
                "sessionUpdate": "user_message_chunk", "messageId": "m", "content": block,
            })),
        );
    }
    assert_eq!(carried(&chunked), expected);
    // Sent again without them, it carries none.
    apply(
        &mut whole,
        wire(json!({
            "sessionUpdate": "user_message", "messageId": "m",
            "content": [{ "type": "text", "text": "Look" }],
        })),
    );
    assert_eq!(carried(&whole), ("Look".to_string(), Vec::new()));
}

#[test]
fn a_block_that_is_not_text_is_said_in_a_line_of_what_it_is() {
    let mut model = AgentModel::default();
    apply(
        &mut model,
        wire(json!({
            "sessionUpdate": "agent_message", "messageId": "m",
            "content": [
                { "type": "text", "text": "The chart:" },
                { "type": "image", "data": "", "mimeType": "image/tiff" },
                { "type": "resource_link", "name": "plan.md", "uri": "file:///w/plan.md" },
            ],
        })),
    );
    let AgentFrameItem::Message(message) = &model.frame.items[0] else {
        panic!("a message");
    };
    assert_eq!(
        message.text,
        "The chart:\n[image: image/tiff]\n\n[link: plan.md (file:///w/plan.md)]\n"
    );

    // In a tool call's content, it is an item of its own.
    apply(
        &mut model,
        wire(json!({
            "sessionUpdate": "tool_call_content_chunk", "toolCallId": "call",
            "content": {
                "type": "content",
                "content": { "type": "audio", "data": "", "mimeType": "audio/wav" },
            },
        })),
    );
    let AgentFrameItem::ToolCall(call) = &model.frame.items[1] else {
        panic!("a tool call");
    };
    assert_eq!(
        call.content,
        [ToolContent::Text("[audio: audio/wav]".to_string())]
    );
}

#[test]
fn a_terminal_is_known_from_its_first_output() {
    let mut model = AgentModel::default();
    apply(
        &mut model,
        wire(json!({
            "sessionUpdate": "terminal_output_chunk", "terminalId": "job_1", "data": "aGk=",
        })),
    );
    let terminal = &model.terminals[0];
    assert_eq!(terminal.terminal_id, "job_1");
    assert_eq!(terminal.command, None);
}

fn session_message(id: &str, sender: &str, recipient: &str) -> v2::SessionUpdate {
    wire(json!({
        "sessionUpdate": "session_message", "messageId": id,
        "senderSessionId": sender, "recipientSessionId": recipient,
    }))
}

fn session_chunk(id: &str, text: &str) -> v2::SessionUpdate {
    wire(json!({
        "sessionUpdate": "session_message_chunk", "messageId": id,
        "content": { "type": "text", "text": text },
    }))
}

fn the_session_message(model: &AgentModel, id: &str) -> SessionMessage {
    (model.frame.items.iter())
        .find_map(|item| match item {
            AgentFrameItem::SessionMessage(message) if message.id == id => Some(message.clone()),
            _ => None,
        })
        .expect("the message is in the frame")
}

#[test]
fn a_message_between_sessions_is_named_by_the_other_session_and_which_way_it_went() {
    let mut model = AgentModel::of_session("parent");
    apply(
        &mut model,
        subagent("child", at_work(), Some("Look for the config")),
    );
    // A chunk before the upsert that names its sessions is kept.
    apply(&mut model, session_chunk("out", "Read the config."));
    apply(&mut model, session_message("out", "parent", "child"));
    apply(&mut model, session_message("in", "child", "parent"));
    apply(&mut model, session_chunk("in", "It is in /etc."));

    let out = the_session_message(&model, "out");
    assert!(out.outgoing);
    assert_eq!(out.peer(), Some("child"));
    assert_eq!(out.peer_title.as_deref(), Some("Look for the config"));
    assert_eq!(out.text, "Read the config.");
    let back = the_session_message(&model, "in");
    assert!(!back.outgoing);
    assert_eq!(back.peer(), Some("child"));

    // The child retires; a title given again still names its messages.
    let idle = v2::StateUpdate::Idle(v2::IdleStateUpdate::new());
    apply(&mut model, subagent("child", Some(idle), None));
    assert!(model.subagents.is_empty());
    apply(
        &mut model,
        subagent("child", at_work(), Some("Config search")),
    );
    assert_eq!(
        the_session_message(&model, "out").peer_title.as_deref(),
        Some("Config search")
    );

    let adapted = crate::agent_view::adapter::adapt(
        &model,
        false,
        0,
        &mut crate::agent_view::adapter::SettledUnits::default(),
    );
    let texts: Vec<String> = (adapted.transcript.units.iter())
        .filter_map(|unit| match &**unit {
            crate::agent_display::Unit::Turn(turn) => Some(turn.parts.clone()),
            _ => None,
        })
        .flatten()
        .filter_map(|part| match part {
            crate::agent_display::TurnPart::Text(text) => Some(text),
            _ => None,
        })
        .collect();
    assert_eq!(
        texts,
        [
            "→ Config search\n\nRead the config.",
            "← Config search\n\nIt is in /etc."
        ]
    );
}

#[test]
fn a_terminal_or_a_session_a_call_shows_is_a_line_naming_it_once_its_name_is_known() {
    let mut model = AgentModel::of_session("parent");
    let shows = |content: serde_json::Value| {
        wire(json!({
            "sessionUpdate": "tool_call_content_chunk", "toolCallId": "call",
            "content": content,
        }))
    };
    apply(
        &mut model,
        shows(json!({ "type": "terminal", "terminalId": "job_1" })),
    );
    apply(
        &mut model,
        shows(json!({ "type": "session", "sessionId": "child" })),
    );
    let labels = |model: &AgentModel| -> Vec<String> {
        let AgentFrameItem::ToolCall(call) = &model.frame.items[0] else {
            panic!("a tool call");
        };
        (call.content.iter())
            .map(|content| match content {
                ToolContent::Reference { label, .. } => label.clone(),
                other => panic!("a reference, not {other:?}"),
            })
            .collect()
    };
    assert_eq!(labels(&model), ["[terminal: job_1]", "[session: child]"]);

    apply(
        &mut model,
        wire(json!({
            "sessionUpdate": "terminal_update", "terminalId": "job_1", "command": "npm test",
        })),
    );
    apply(
        &mut model,
        subagent("child", at_work(), Some("Run the tests")),
    );
    assert_eq!(
        labels(&model),
        ["[terminal: npm test]", "[session: Run the tests]"]
    );
}

#[test]
fn a_users_message_and_the_agents_of_one_id_are_two() {
    let mut model = AgentModel::default();
    apply(&mut model, user_message("m", "question"));
    apply(&mut model, agent_chunk("m", "answer"));
    let said: Vec<(MessageRole, &str)> = (model.frame.items.iter())
        .filter_map(|item| match item {
            AgentFrameItem::Message(message) => Some((message.role, message.text.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(
        said,
        [
            (MessageRole::User, "question"),
            (MessageRole::Assistant, "answer")
        ]
    );
}

fn turn_ends(model: &AgentModel) -> Vec<TurnEndReason> {
    (model.frame.items.iter())
        .filter_map(|item| match item {
            AgentFrameItem::TurnEnded { reason, .. } => Some(*reason),
            _ => None,
        })
        .collect()
}

#[test]
fn idle_ends_work_once_and_only_after_work() {
    let mut model = AgentModel::default();
    // A resumed session is told it is idle, with how its last work ended:
    // that ends no work here.
    apply(&mut model, idle(Some(v2::StopReason::EndTurn)));
    assert!(turn_ends(&model).is_empty());
    assert_eq!(model.frame.status(), Some(SessionStatus::Completed));

    apply(&mut model, running());
    apply(&mut model, idle(None));
    apply(&mut model, idle(Some(v2::StopReason::Refusal)));
    // Idle without a reason ends the work; idle again ends nothing more.
    assert_eq!(turn_ends(&model), [TurnEndReason::Unrecognized]);

    apply(&mut model, running());
    apply(&mut model, idle(Some(v2::StopReason::MaxTokens)));
    assert_eq!(
        turn_ends(&model),
        [TurnEndReason::Unrecognized, TurnEndReason::MaxTokens]
    );
    assert_eq!(model.frame.status(), Some(SessionStatus::Paused));
}

#[test]
fn an_unknown_state_is_not_shown_as_running_and_ends_no_work() {
    let mut model = AgentModel::default();
    apply(&mut model, user_message("m", "go"));
    apply(&mut model, running());
    apply(
        &mut model,
        wire(json!({ "sessionUpdate": "state_update", "state": "unknown" })),
    );
    assert_eq!(model.frame.status(), Some(SessionStatus::Unknown));
    assert!(turn_ends(&model).is_empty());
    let live = |model: &AgentModel| {
        let adapted = crate::agent_view::adapter::adapt(
            model,
            false,
            0,
            &mut crate::agent_view::adapter::SettledUnits::default(),
        );
        (adapted.transcript.units.iter()).find_map(|unit| match &**unit {
            crate::agent_display::Unit::Turn(turn) => turn.live.clone(),
            _ => None,
        })
    };
    assert_eq!(live(&model), Some(crate::agent_display::Live::Unknown));

    // A state this client does not know is busy.
    apply(
        &mut model,
        wire(json!({ "sessionUpdate": "state_update", "state": "_dreaming" })),
    );
    assert_eq!(model.frame.status(), Some(SessionStatus::Running));
    assert_eq!(live(&model), Some(crate::agent_display::Live::Busy));

    apply(&mut model, idle(Some(v2::StopReason::EndTurn)));
    assert_eq!(turn_ends(&model), [TurnEndReason::Completed]);
}

/// The status a call the turn left unfinished is shown with, when the
/// turn's idle state reported `background` as given.
fn left_with(background: Option<serde_json::Value>) -> crate::agent_display::CallStatus {
    let mut model = AgentModel::default();
    apply(&mut model, user_message("m", "go"));
    apply(&mut model, running());
    let call = tool_update("call", Some(v2::ToolCallStatus::InProgress), Some("bash"));
    apply(&mut model, v2::SessionUpdate::ToolCallUpdate(call));
    let mut idle =
        json!({ "sessionUpdate": "state_update", "state": "idle", "stopReason": "end_turn" });
    if let Some(background) = background {
        idle["background"] = background;
    }
    apply(&mut model, wire(idle));
    let adapted = crate::agent_view::adapter::adapt(
        &model,
        false,
        0,
        &mut crate::agent_view::adapter::SettledUnits::default(),
    );
    (adapted.transcript.units.iter())
        .find_map(|unit| match &**unit {
            crate::agent_display::Unit::Turn(turn) => {
                turn.parts.iter().find_map(|part| match part {
                    crate::agent_display::TurnPart::Receipt(receipt) => {
                        Some(receipt.calls[0].status)
                    }
                    _ => None,
                })
            }
            _ => None,
        })
        .expect("the call is in a receipt")
}

#[test]
fn a_call_left_unfinished_is_cancelled_only_when_the_background_reported_leaves_it_out() {
    use crate::agent_display::CallStatus;
    assert_eq!(left_with(Some(json!([]))), CallStatus::Cancelled);
    assert_eq!(left_with(None), CallStatus::Unfinished);
    let listed = json!([{ "type": "tool_call", "toolCallId": "call" }]);
    assert_eq!(left_with(Some(listed)), CallStatus::Unfinished);
}

#[test]
fn a_cancel_sent_shows_the_calls_cancelled_but_those_in_the_background() {
    let mut model = AgentModel::default();
    apply(&mut model, user_message("m", "go"));
    apply(
        &mut model,
        wire(json!({
            "sessionUpdate": "state_update", "state": "running",
            "background": [{ "type": "tool_call", "toolCallId": "server" }],
        })),
    );
    for id in ["edit", "server"] {
        let call = tool_update(id, Some(v2::ToolCallStatus::InProgress), Some("bash"));
        apply(&mut model, v2::SessionUpdate::ToolCallUpdate(call));
    }
    model.apply(AgentEvent::CancelSent);
    let statuses: Vec<ToolCallStatus> = (model.frame.items.iter())
        .filter_map(|item| match item {
            AgentFrameItem::ToolCall(call) => Some(call.status),
            _ => None,
        })
        .collect();
    assert_eq!(
        statuses,
        [ToolCallStatus::Cancelled, ToolCallStatus::InProgress]
    );
}

#[test]
fn what_ran_on_a_connection_that_ended_is_not_shown_as_going_on() {
    let mut model = AgentModel::default();
    apply(&mut model, subagent("child", at_work(), Some("Explore")));
    apply(
        &mut model,
        wire(json!({
            "sessionUpdate": "state_update", "state": "running",
            "background": [{ "type": "terminal", "terminalId": "job_1" }],
        })),
    );
    apply(
        &mut model,
        wire(json!({ "sessionUpdate": "terminal_update", "terminalId": "job_1" })),
    );
    model.apply(AgentEvent::Ended);
    assert!(model.subagents.is_empty());
    assert!(model.terminals.is_empty());
    assert!(model.background.is_empty());
}

#[test]
fn a_tool_calls_status_cleared_is_pending_and_one_not_known_is_in_progress() {
    let mut model = AgentModel::default();
    let status = |model: &AgentModel| match &model.frame.items[0] {
        AgentFrameItem::ToolCall(call) => call.status,
        _ => panic!("a tool call"),
    };
    let told = |status: serde_json::Value| {
        wire(json!({ "sessionUpdate": "tool_call_update", "toolCallId": "call", "status": status }))
    };
    apply(&mut model, told(json!("paused")));
    assert_eq!(status(&model), ToolCallStatus::Paused);
    apply(&mut model, told(json!("_waiting")));
    assert_eq!(status(&model), ToolCallStatus::InProgress);
    apply(&mut model, told(json!(null)));
    assert_eq!(status(&model), ToolCallStatus::Pending);
}

#[test]
fn a_request_says_of_its_tool_call_what_an_update_would() {
    let mut model = AgentModel::default();
    let mut request = permission_request("call");
    let call = v2::ToolCallUpdate::new("call")
        .title("Write notes.md".to_string())
        .status(v2::ToolCallStatus::Pending);
    request.subject = Some(v2::RequestPermissionSubject::ToolCall(Box::new(
        v2::ToolCallPermissionSubject::new(call),
    )));
    let permission = Permission::from_request(
        &request,
        &v2::SessionId::new("session"),
        &serde_json::Value::Null,
    )
    .expect("the request names its tool call");
    model.apply(AgentEvent::PermissionRequested(
        permission,
        Box::new(request),
    ));
    // The call is made, titled, before the prompt for it.
    let titles: Vec<&str> = (model.frame.items.iter())
        .filter_map(|item| match item {
            AgentFrameItem::ToolCall(call) => Some(call.title.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(titles, ["Write notes.md"]);
    assert!(matches!(
        model.frame.items[1],
        AgentFrameItem::Permission(_)
    ));
}

fn adapted(model: &AgentModel) -> crate::agent_display::Transcript {
    crate::agent_view::adapter::adapt(
        model,
        false,
        0,
        &mut crate::agent_view::adapter::SettledUnits::default(),
    )
    .transcript
}

fn items_plan(id: &str, statuses: &[&str]) -> v2::SessionUpdate {
    let entries: Vec<serde_json::Value> = (statuses.iter().enumerate())
        .map(|(index, status)| {
            json!({ "content": format!("step {}", index + 1), "priority": "medium", "status": status })
        })
        .collect();
    wire(json!({
        "sessionUpdate": "plan_update",
        "plan": { "type": "items", "planId": id, "entries": entries },
    }))
}

#[test]
fn the_plan_shown_is_the_one_changed_last_with_something_in_it() {
    let mut model = AgentModel::default();
    apply(
        &mut model,
        items_plan("todo", &["completed", "in_progress", "pending"]),
    );
    let plan = adapted(&model).plan.expect("a plan");
    assert_eq!(plan.summary, "Plan · step 2");
    assert_eq!(plan.left.as_deref(), Some("2 left"));

    // Another plan, as Markdown, is named by its first heading.
    apply(
        &mut model,
        wire(json!({
            "sessionUpdate": "plan_update",
            "plan": { "type": "markdown", "planId": "mode", "content": "# Do it\n\nThen more." },
        })),
    );
    let plan = adapted(&model).plan.expect("a plan");
    assert_eq!(plan.summary, "Plan · Do it");
    assert_eq!(
        plan.body,
        crate::agent_display::PlanViewBody::Markdown("# Do it\n\nThen more.".to_string())
    );

    // Removed, the one before is shown again; emptied, none.
    apply(
        &mut model,
        wire(json!({ "sessionUpdate": "plan_removed", "planId": "mode" })),
    );
    assert_eq!(
        adapted(&model).plan.expect("a plan").summary,
        "Plan · step 2"
    );
    apply(&mut model, items_plan("todo", &[]));
    assert_eq!(adapted(&model).plan, None);

    // A plan with no entry under way says how far it is.
    apply(&mut model, items_plan("todo", &["completed", "pending"]));
    assert_eq!(adapted(&model).plan.expect("a plan").summary, "Plan · 1/2");
    apply(&mut model, items_plan("todo", &["completed", "cancelled"]));
    assert_eq!(
        adapted(&model).plan.expect("a plan").summary,
        "Plan · All done"
    );

    // One removed that was never told of is let be.
    apply(
        &mut model,
        wire(json!({ "sessionUpdate": "plan_removed", "planId": "unknown" })),
    );
    assert!(adapted(&model).plan.is_some());
}

#[test]
fn the_usage_says_the_context_and_the_cost_and_warns_near_the_end() {
    let mut model = AgentModel::default();
    assert_eq!(adapted(&model).usage, None);
    let usage = |used: u64, cost: serde_json::Value| {
        let mut update = json!({ "sessionUpdate": "usage_update", "used": used, "size": 200_000 });
        if !cost.is_null() || used == 0 {
            update["cost"] = cost;
        }
        wire(update)
    };
    apply(
        &mut model,
        usage(84_250, json!({ "amount": 0.42, "currency": "USD" })),
    );
    let shown = adapted(&model).usage.expect("usage");
    assert_eq!(shown.text, "84.2k/200k (42%) · $0.42");
    assert!(!shown.warning);

    // An update without a cost keeps the last one.
    apply(&mut model, usage(172_000, serde_json::Value::Null));
    let shown = adapted(&model).usage.expect("usage");
    assert_eq!(shown.text, "172k/200k (86%) · $0.42");
    assert!(shown.warning);

    // A cost cleared is gone.
    apply(
        &mut model,
        wire(
            json!({ "sessionUpdate": "usage_update", "used": 950, "size": 200_000, "cost": null }),
        ),
    );
    assert_eq!(adapted(&model).usage.expect("usage").text, "950/200k (0%)");
    apply(
        &mut model,
        wire(json!({ "sessionUpdate": "usage_update", "size": null })),
    );
    assert_eq!(adapted(&model).usage.unwrap().text, "950 tokens used");
    apply(
        &mut model,
        wire(json!({ "sessionUpdate": "usage_update", "used": null })),
    );
    assert!(adapted(&model).usage.is_none());
    apply(
        &mut model,
        wire(json!({ "sessionUpdate": "usage_update", "size": 1000 })),
    );
    assert_eq!(adapted(&model).usage.unwrap().text, "1k token limit");
}

/// An image an agent says is kept where it is among the message's text,
/// and one a tool call produced among what the call produced, each as a
/// URL an `img` draws; whether the message comes whole or in chunks. An
/// image in a format none draws stays a line of what it is.
#[test]
fn an_agents_images_are_kept_where_they_are_among_its_text() {
    let blocks = json!([
        { "type": "text", "text": "Before." },
        { "type": "image", "data": "AAAA", "mimeType": "image/png" },
        { "type": "image", "data": "BBBB", "mimeType": "image/jpeg" },
        { "type": "text", "text": "After." },
        { "type": "image", "data": "CCCC", "mimeType": "image/tiff" },
    ]);
    let said = |model: &AgentModel| {
        let adapted = crate::agent_view::adapter::adapt(
            model,
            false,
            0,
            &mut crate::agent_view::adapter::SettledUnits::default(),
        );
        (adapted.transcript.units.iter())
            .filter_map(|unit| match &**unit {
                crate::agent_display::Unit::Turn(turn) => Some(turn.parts.clone()),
                _ => None,
            })
            .flatten()
            .collect::<Vec<_>>()
    };
    let expected = [
        crate::agent_display::TurnPart::Text("Before.".to_string()),
        crate::agent_display::TurnPart::Images(vec![
            "data:image/png;base64,AAAA".into(),
            "data:image/jpeg;base64,BBBB".into(),
        ]),
        crate::agent_display::TurnPart::Text("After.\n[image: image/tiff]\n".to_string()),
    ];
    let mut whole = AgentModel::default();
    apply(
        &mut whole,
        wire(json!({ "sessionUpdate": "agent_message", "messageId": "m", "content": blocks })),
    );
    assert_eq!(said(&whole), expected);
    let mut chunked = AgentModel::default();
    for block in blocks.as_array().unwrap() {
        apply(
            &mut chunked,
            wire(json!({
                "sessionUpdate": "agent_message_chunk", "messageId": "m", "content": block,
            })),
        );
    }
    assert_eq!(said(&chunked), expected);
    // Written again without them, it has none.
    apply(
        &mut whole,
        wire(json!({
            "sessionUpdate": "agent_message", "messageId": "m",
            "content": [{ "type": "text", "text": "Only this." }],
        })),
    );
    assert_eq!(
        said(&whole),
        [crate::agent_display::TurnPart::Text(
            "Only this.".to_string()
        )]
    );

    let mut model = AgentModel::default();
    for content in [
        json!({ "type": "text", "text": "Saved." }),
        json!({ "type": "image", "data": "AAAA", "mimeType": "image/png" }),
    ] {
        apply(
            &mut model,
            wire(json!({
                "sessionUpdate": "tool_call_content_chunk", "toolCallId": "call",
                "content": { "type": "content", "content": content },
            })),
        );
    }
    let produced: Vec<_> = (model.frame.items.iter())
        .filter_map(|item| match item {
            AgentFrameItem::ToolCall(call) => Some(call.content.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(
        produced,
        [
            ToolContent::Text("Saved.".to_string()),
            ToolContent::Image("data:image/png;base64,AAAA".into()),
        ]
    );
}

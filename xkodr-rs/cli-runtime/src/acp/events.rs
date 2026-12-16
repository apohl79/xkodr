use agent_client_protocol::Client;
use agent_client_protocol::Result as AcpResult;
use agent_client_protocol::v1::ConnectionTo;
use agent_client_protocol::v1::schema::ContentBlock;
use agent_client_protocol::v1::schema::ContentChunk;
use agent_client_protocol::v1::schema::MessageId;
use agent_client_protocol::v1::schema::PermissionOption;
use agent_client_protocol::v1::schema::PermissionOptionKind;
use agent_client_protocol::v1::schema::Plan;
use agent_client_protocol::v1::schema::PlanEntry;
use agent_client_protocol::v1::schema::PlanEntryPriority;
use agent_client_protocol::v1::schema::PlanEntryStatus;
use agent_client_protocol::v1::schema::RequestPermissionOutcome;
use agent_client_protocol::v1::schema::RequestPermissionRequest;
use agent_client_protocol::v1::schema::SessionId;
use agent_client_protocol::v1::schema::SessionNotification;
use agent_client_protocol::v1::schema::SessionUpdate;
use agent_client_protocol::v1::schema::StopReason;
use agent_client_protocol::v1::schema::TextContent;
use agent_client_protocol::v1::schema::ToolCall;
use agent_client_protocol::v1::schema::ToolCallStatus;
use agent_client_protocol::v1::schema::ToolCallUpdate;
use agent_client_protocol::v1::schema::ToolCallUpdateFields;
use agent_client_protocol::v1::schema::ToolKind;
use agent_client_protocol::v1::schema::UsageUpdate;
use serde_json::Value;
use std::sync::Arc;
use tokio::sync::mpsc;
use xkodr_app_server_client::InProcessAppServerClient;
use xkodr_app_server_client::InProcessServerEvent;
use xkodr_app_server_protocol::CommandExecutionApprovalDecision;
use xkodr_app_server_protocol::CommandExecutionRequestApprovalResponse;
use xkodr_app_server_protocol::CommandExecutionStatus;
use xkodr_app_server_protocol::DynamicToolCallStatus;
use xkodr_app_server_protocol::FileChangeApprovalDecision;
use xkodr_app_server_protocol::FileChangeRequestApprovalResponse;
use xkodr_app_server_protocol::McpToolCallStatus;
use xkodr_app_server_protocol::PatchApplyStatus;
use xkodr_app_server_protocol::ServerNotification;
use xkodr_app_server_protocol::ServerRequest;
use xkodr_app_server_protocol::ThreadItem;
use xkodr_app_server_protocol::Turn;
use xkodr_app_server_protocol::TurnPlanStepStatus;
use xkodr_app_server_protocol::TurnStatus;

use super::session::AppEvent;
use super::session::AppState;
use super::session::ServerResolution;
use super::session::event_thread_id;

pub(crate) async fn run(
    mut client: InProcessAppServerClient,
    state: Arc<AppState>,
    connection: ConnectionTo<Client>,
    mut resolutions: mpsc::UnboundedReceiver<ServerResolution>,
) -> AcpResult<()> {
    loop {
        tokio::select! {
            event = client.next_event() => {
                let Some(event) = event else {
                    return Ok(());
                };
                match event {
                    InProcessServerEvent::ServerNotification(notification) => {
                        if let Some(thread_id) = event_thread_id(&notification)
                            && let Some(active) = state.active_for_thread(thread_id).await
                        {
                            active.forward(notification);
                        }
                    }
                    InProcessServerEvent::ServerRequest(request) => {
                        handle_server_request(&state, &connection, request).await;
                    }
                    InProcessServerEvent::Lagged { skipped } => {
                        tracing::warn!(skipped, "ACP app-server event stream lagged");
                    }
                }
            }
            resolution = resolutions.recv() => {
                let Some(resolution) = resolution else {
                    continue;
                };
                let _ = client.resolve_server_request(resolution.request_id, resolution.result).await;
            }
        }
    }
}

async fn handle_server_request(
    state: &Arc<AppState>,
    connection: &ConnectionTo<Client>,
    request: ServerRequest,
) {
    match request {
        ServerRequest::CommandExecutionRequestApproval { request_id, params } => {
            let thread_id = params.thread_id.clone();
            state
                .register_approval(&thread_id, request_id.clone())
                .await;
            let state = state.clone();
            let connection = connection.clone();
            tokio::spawn(async move {
                let decision = request_permission(
                    &connection,
                    &thread_id,
                    params.item_id,
                    "Run command",
                    "shell",
                    ToolKind::Execute,
                    serde_json::json!({
                        "command": params.command,
                        "cwd": params.cwd
                    }),
                )
                .await;
                let result =
                    serde_json::to_value(CommandExecutionRequestApprovalResponse { decision })
                        .unwrap_or_else(|_| serde_json::json!({"decision": "cancel"}));
                state.finish_approval(&thread_id, request_id, result).await;
            });
        }
        ServerRequest::FileChangeRequestApproval { request_id, params } => {
            let thread_id = params.thread_id.clone();
            state
                .register_approval(&thread_id, request_id.clone())
                .await;
            let state = state.clone();
            let connection = connection.clone();
            tokio::spawn(async move {
                let decision = request_permission(
                    &connection,
                    &thread_id,
                    params.item_id,
                    "Apply file changes",
                    "apply_patch",
                    ToolKind::Edit,
                    serde_json::json!({"reason": params.reason, "grantRoot": params.grant_root}),
                )
                .await;
                let result = serde_json::to_value(FileChangeRequestApprovalResponse {
                    decision: match decision {
                        CommandExecutionApprovalDecision::Accept => {
                            FileChangeApprovalDecision::Accept
                        }
                        CommandExecutionApprovalDecision::AcceptForSession => {
                            FileChangeApprovalDecision::AcceptForSession
                        }
                        CommandExecutionApprovalDecision::Decline => {
                            FileChangeApprovalDecision::Decline
                        }
                        CommandExecutionApprovalDecision::Cancel
                        | CommandExecutionApprovalDecision::AcceptWithExecpolicyAmendment {
                            ..
                        } => FileChangeApprovalDecision::Cancel,
                    },
                })
                .unwrap_or_else(|_| serde_json::json!({"decision": "cancel"}));
                state.finish_approval(&thread_id, request_id, result).await;
            });
        }
        _ => {}
    }
}

async fn request_permission(
    connection: &ConnectionTo<Client>,
    thread_id: &str,
    item_id: String,
    title: &str,
    name: &str,
    kind: ToolKind,
    raw_input: Value,
) -> CommandExecutionApprovalDecision {
    let update = ToolCallUpdate::new(
        item_id,
        ToolCallUpdateFields::new()
            .title(title)
            .name(name)
            .kind(kind)
            .status(ToolCallStatus::Pending)
            .raw_input(raw_input),
    );
    let options = vec![
        PermissionOption::new("allow-once", "Allow once", PermissionOptionKind::AllowOnce),
        PermissionOption::new(
            "allow-always",
            "Allow for this session",
            PermissionOptionKind::AllowAlways,
        ),
        PermissionOption::new("reject-once", "Reject", PermissionOptionKind::RejectOnce),
        PermissionOption::new(
            "reject-always",
            "Reject for this session",
            PermissionOptionKind::RejectAlways,
        ),
    ];
    let request = RequestPermissionRequest::new(SessionId::new(thread_id), update, options);
    let Ok(response) = connection.send_request(request).block_task().await else {
        return CommandExecutionApprovalDecision::Decline;
    };
    match response.outcome {
        RequestPermissionOutcome::Cancelled => CommandExecutionApprovalDecision::Cancel,
        RequestPermissionOutcome::Selected(selected) => {
            match selected.option_id.to_string().as_str() {
                "allow-once" => CommandExecutionApprovalDecision::Accept,
                "allow-always" => CommandExecutionApprovalDecision::AcceptForSession,
                "reject-once" | "reject-always" => CommandExecutionApprovalDecision::Decline,
                _ => CommandExecutionApprovalDecision::Decline,
            }
        }
        _ => CommandExecutionApprovalDecision::Decline,
    }
}

pub(crate) async fn send_live_update(
    connection: &ConnectionTo<Client>,
    state: &AppState,
    session_id: &str,
    turn_id: &str,
    event: AppEvent,
) -> Option<std::result::Result<StopReason, String>> {
    match event {
        ServerNotification::AgentMessageDelta(event) => {
            send_update(
                connection,
                session_id,
                SessionUpdate::AgentMessageChunk(
                    ContentChunk::new(ContentBlock::Text(TextContent::new(event.delta)))
                        .message_id(MessageId::new(event.item_id)),
                ),
            )
            .ok();
        }
        ServerNotification::ReasoningSummaryTextDelta(event) => {
            send_thought(connection, session_id, event.item_id, event.delta).ok();
        }
        ServerNotification::ReasoningTextDelta(event) => {
            send_thought(connection, session_id, event.item_id, event.delta).ok();
        }
        ServerNotification::PlanDelta(_) => {}
        ServerNotification::TurnPlanUpdated(event) => {
            let entries = event
                .plan
                .into_iter()
                .map(|step| {
                    PlanEntry::new(
                        step.step,
                        PlanEntryPriority::Medium,
                        match step.status {
                            TurnPlanStepStatus::Pending => PlanEntryStatus::Pending,
                            TurnPlanStepStatus::InProgress => PlanEntryStatus::InProgress,
                            TurnPlanStepStatus::Completed => PlanEntryStatus::Completed,
                        },
                    )
                })
                .collect();
            if state.plan_supported() {
                send_update(
                    connection,
                    session_id,
                    SessionUpdate::Plan(Plan::new(entries)),
                )
                .ok();
            }
        }
        ServerNotification::ItemStarted(event) => {
            if let Some(tool_call) = tool_call(&event.item) {
                send_update(connection, session_id, SessionUpdate::ToolCall(tool_call)).ok();
            }
        }
        ServerNotification::ItemCompleted(event) => {
            if let Some(update) = tool_call_update(&event.item) {
                send_update(
                    connection,
                    session_id,
                    SessionUpdate::ToolCallUpdate(update),
                )
                .ok();
            }
        }
        ServerNotification::ThreadTokenUsageUpdated(event) => {
            let usage = event.token_usage;
            let used = usage.total.total_tokens.max(0) as u64;
            let size = usage.model_context_window.unwrap_or_default().max(0) as u64;
            let meta = serde_json::from_value(serde_json::json!({
                "xkodr/tokenUsage": {
                    "total": usage.total,
                    "last": usage.last,
                }
            }))
            .ok();
            let update = UsageUpdate::new(used, size).meta(meta);
            send_update(connection, session_id, SessionUpdate::UsageUpdate(update)).ok();
        }
        ServerNotification::Error(event) if event.turn_id == turn_id && !event.will_retry => {
            return Some(Err(event.error.message));
        }
        ServerNotification::TurnCompleted(event) if event.turn.id == turn_id => {
            return Some(match event.turn.status {
                TurnStatus::Interrupted => Ok(StopReason::Cancelled),
                TurnStatus::Completed => Ok(StopReason::EndTurn),
                TurnStatus::Failed => Err(event
                    .turn
                    .error
                    .map(|error| error.message)
                    .unwrap_or_else(|| "Xkodr prompt turn failed".to_string())),
                TurnStatus::InProgress => {
                    Err("Xkodr reported an incomplete prompt turn".to_string())
                }
            });
        }
        _ => {}
    }
    None
}

fn send_thought(
    connection: &ConnectionTo<Client>,
    session_id: &str,
    message_id: String,
    text: String,
) -> AcpResult<()> {
    send_update(
        connection,
        session_id,
        SessionUpdate::AgentThoughtChunk(
            ContentChunk::new(ContentBlock::Text(TextContent::new(text)))
                .message_id(MessageId::new(message_id)),
        ),
    )
}

fn send_update(
    connection: &ConnectionTo<Client>,
    session_id: &str,
    update: SessionUpdate,
) -> AcpResult<()> {
    connection.send_notification(SessionNotification::new(SessionId::new(session_id), update))
}

fn tool_call(item: &ThreadItem) -> Option<ToolCall> {
    let view = ToolCallView::from_item(item)?;
    Some(
        ToolCall::new(view.id, view.title)
            .name(view.name)
            .kind(view.kind)
            .status(view.status)
            .raw_input(view.input)
            .raw_output(view.output),
    )
}

fn tool_call_update(item: &ThreadItem) -> Option<ToolCallUpdate> {
    let view = ToolCallView::from_item(item)?;
    Some(ToolCallUpdate::new(
        view.id,
        ToolCallUpdateFields::new()
            .title(view.title)
            .name(view.name)
            .kind(view.kind)
            .status(view.status)
            .raw_output(view.output),
    ))
}

struct ToolCallView {
    id: String,
    title: String,
    name: String,
    kind: ToolKind,
    status: ToolCallStatus,
    input: Value,
    output: Option<Value>,
}

impl ToolCallView {
    fn from_item(item: &ThreadItem) -> Option<Self> {
        match item {
            ThreadItem::CommandExecution {
                id,
                command,
                cwd,
                status,
                aggregated_output,
                exit_code,
                ..
            } => Some(Self {
                id: id.clone(),
                title: command.clone(),
                name: "shell".to_string(),
                kind: ToolKind::Execute,
                status: match status {
                    CommandExecutionStatus::InProgress => ToolCallStatus::InProgress,
                    CommandExecutionStatus::Completed => ToolCallStatus::Completed,
                    CommandExecutionStatus::Failed | CommandExecutionStatus::Declined => {
                        ToolCallStatus::Failed
                    }
                },
                input: serde_json::json!({"command": command, "cwd": cwd}),
                output: aggregated_output
                    .as_ref()
                    .map(|output| serde_json::json!({"output": output, "exitCode": exit_code})),
            }),
            ThreadItem::McpToolCall {
                id,
                server,
                tool,
                arguments,
                status,
                result,
                error,
                ..
            } => Some(Self {
                id: id.clone(),
                title: format!("{server}: {tool}"),
                name: tool.clone(),
                kind: ToolKind::Other,
                status: match status {
                    McpToolCallStatus::InProgress => ToolCallStatus::InProgress,
                    McpToolCallStatus::Completed => ToolCallStatus::Completed,
                    McpToolCallStatus::Failed => ToolCallStatus::Failed,
                },
                input: arguments.clone(),
                output: result
                    .as_ref()
                    .and_then(|result| serde_json::to_value(result).ok())
                    .or_else(|| {
                        error
                            .as_ref()
                            .and_then(|error| serde_json::to_value(error).ok())
                    }),
            }),
            ThreadItem::DynamicToolCall {
                id,
                tool,
                arguments,
                status,
                content_items,
                success,
                ..
            } => Some(Self {
                id: id.clone(),
                title: tool.clone(),
                name: tool.clone(),
                kind: ToolKind::Other,
                status: match status {
                    DynamicToolCallStatus::InProgress => ToolCallStatus::InProgress,
                    DynamicToolCallStatus::Completed => ToolCallStatus::Completed,
                    DynamicToolCallStatus::Failed => ToolCallStatus::Failed,
                },
                input: arguments.clone(),
                output: serde_json::to_value(content_items)
                    .ok()
                    .map(|content| serde_json::json!({"success": success, "content": content})),
            }),
            ThreadItem::FileChange {
                id,
                changes,
                status,
            } => Some(Self {
                id: id.clone(),
                title: "Apply file changes".to_string(),
                name: "apply_patch".to_string(),
                kind: ToolKind::Edit,
                status: match status {
                    PatchApplyStatus::InProgress => ToolCallStatus::InProgress,
                    PatchApplyStatus::Completed => ToolCallStatus::Completed,
                    PatchApplyStatus::Failed | PatchApplyStatus::Declined => ToolCallStatus::Failed,
                },
                input: serde_json::json!({"changes": changes}),
                output: None,
            }),
            _ => None,
        }
    }
}

pub(crate) fn replay_item(
    connection: &ConnectionTo<Client>,
    session_id: &str,
    _turn: &Turn,
    item: &ThreadItem,
) -> AcpResult<()> {
    match item {
        ThreadItem::UserMessage { id, content, .. } => {
            for input in content {
                if let xkodr_app_server_protocol::UserInput::Text { text, .. } = input {
                    send_update(
                        connection,
                        session_id,
                        SessionUpdate::UserMessageChunk(
                            ContentChunk::new(ContentBlock::Text(TextContent::new(text.clone())))
                                .message_id(MessageId::new(id.clone())),
                        ),
                    )?;
                }
            }
        }
        ThreadItem::AgentMessage { id, text, .. } => {
            send_update(
                connection,
                session_id,
                SessionUpdate::AgentMessageChunk(
                    ContentChunk::new(ContentBlock::Text(TextContent::new(text.clone())))
                        .message_id(MessageId::new(id.clone())),
                ),
            )?;
        }
        ThreadItem::Reasoning { id, summary, .. } => {
            for text in summary {
                send_thought(connection, session_id, id.clone(), text.clone())?;
            }
        }
        _ => {
            if let Some(tool_call) = tool_call(item) {
                send_update(connection, session_id, SessionUpdate::ToolCall(tool_call))?;
            }
        }
    }
    Ok(())
}

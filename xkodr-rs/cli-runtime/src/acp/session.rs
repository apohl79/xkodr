use agent_client_protocol::Client;
use agent_client_protocol::v1::ConnectionTo;
use agent_client_protocol::v1::schema::ContentBlock;
use agent_client_protocol::v1::schema::LoadSessionRequest;
use agent_client_protocol::v1::schema::LoadSessionResponse;
use agent_client_protocol::v1::schema::McpServer;
use agent_client_protocol::v1::schema::NewSessionRequest;
use agent_client_protocol::v1::schema::NewSessionResponse;
use agent_client_protocol::v1::schema::PromptRequest;
use agent_client_protocol::v1::schema::PromptResponse;
use serde_json::Value;
use std::collections::HashMap;
use std::collections::HashSet;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::AtomicI64;
use std::sync::atomic::Ordering;
use tokio::sync::Mutex;
use tokio::sync::mpsc;
use tokio::sync::watch;
use xkodr_app_server_client::InProcessAppServerRequestHandle;
use xkodr_app_server_protocol::ClientRequest;
use xkodr_app_server_protocol::RequestId as AppServerRequestId;
use xkodr_app_server_protocol::ServerNotification;
use xkodr_app_server_protocol::ThreadResumeParams;
use xkodr_app_server_protocol::ThreadResumeResponse;
use xkodr_app_server_protocol::ThreadStartParams;
use xkodr_app_server_protocol::ThreadStartResponse;
use xkodr_app_server_protocol::TurnInterruptParams;
use xkodr_app_server_protocol::TurnInterruptResponse;
use xkodr_app_server_protocol::TurnStartParams;
use xkodr_app_server_protocol::TurnStartResponse;
use xkodr_app_server_protocol::TurnStatus;
use xkodr_app_server_protocol::UserInput;

use super::events;

pub(crate) type AppEvent = ServerNotification;

pub(crate) struct ServerResolution {
    pub request_id: AppServerRequestId,
    pub result: Value,
}

#[derive(Clone)]
struct SessionData {
    cwd: PathBuf,
    mcp_servers: HashMap<String, Value>,
}

pub(crate) struct ActivePrompt {
    turn_id: StdMutex<Option<String>>,
    buffered: StdMutex<VecDeque<AppEvent>>,
    event_tx: mpsc::UnboundedSender<AppEvent>,
    cancel_tx: watch::Sender<bool>,
}

impl ActivePrompt {
    fn new() -> (
        Self,
        mpsc::UnboundedReceiver<AppEvent>,
        watch::Receiver<bool>,
    ) {
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let (cancel_tx, cancel_rx) = watch::channel(false);
        (
            Self {
                turn_id: StdMutex::new(None),
                buffered: StdMutex::new(VecDeque::new()),
                event_tx,
                cancel_tx,
            },
            event_rx,
            cancel_rx,
        )
    }

    fn set_turn_id(&self, turn_id: String) {
        let Ok(mut current) = self.turn_id.lock() else {
            return;
        };
        *current = Some(turn_id.clone());
        drop(current);
        if let Ok(mut buffered) = self.buffered.lock() {
            while let Some(event) = buffered.pop_front() {
                if event_turn_id(&event).as_deref() == Some(&turn_id) {
                    let _ = self.event_tx.send(event);
                }
            }
        }
    }

    pub(crate) fn forward(&self, event: AppEvent) {
        let Some(turn_id) = event_turn_id(&event) else {
            return;
        };
        let expected_turn = self.turn_id.lock().ok().and_then(|id| id.clone());
        match expected_turn {
            Some(expected_turn) if expected_turn == turn_id => {
                let _ = self.event_tx.send(event);
            }
            Some(_) => {}
            None => {
                if let Ok(mut buffered) = self.buffered.lock()
                    && buffered.len() < 256
                {
                    buffered.push_back(event);
                }
            }
        }
    }
}

pub(crate) struct AppState {
    request: InProcessAppServerRequestHandle,
    sessions: Mutex<HashMap<String, SessionData>>,
    active: Mutex<HashMap<String, Arc<ActivePrompt>>>,
    next_request_id: AtomicI64,
    plan_supported: std::sync::atomic::AtomicBool,
    pending_approvals: Mutex<HashMap<String, HashSet<AppServerRequestId>>>,
    resolution_tx: mpsc::UnboundedSender<ServerResolution>,
}

impl AppState {
    pub(crate) fn new(
        request: InProcessAppServerRequestHandle,
    ) -> (Self, mpsc::UnboundedReceiver<ServerResolution>) {
        let (resolution_tx, resolution_rx) = mpsc::unbounded_channel();
        (
            Self {
                request,
                sessions: Mutex::new(HashMap::new()),
                active: Mutex::new(HashMap::new()),
                next_request_id: AtomicI64::new(1),
                plan_supported: std::sync::atomic::AtomicBool::new(false),
                pending_approvals: Mutex::new(HashMap::new()),
                resolution_tx,
            },
            resolution_rx,
        )
    }

    pub(crate) fn set_plan_supported(&self, supported: bool) {
        self.plan_supported.store(supported, Ordering::Relaxed);
    }

    pub(crate) fn plan_supported(&self) -> bool {
        self.plan_supported.load(Ordering::Relaxed)
    }

    pub(crate) fn next_request_id(&self) -> AppServerRequestId {
        AppServerRequestId::Integer(self.next_request_id.fetch_add(1, Ordering::Relaxed))
    }

    pub(crate) async fn new_session(
        &self,
        request: NewSessionRequest,
    ) -> std::result::Result<NewSessionResponse, String> {
        if !request.cwd.is_absolute() {
            return Err("ACP session cwd must be absolute".to_string());
        }
        let mcp_servers = map_mcp_servers(request.mcp_servers)?;
        let response: ThreadStartResponse = self
            .request
            .request_typed(ClientRequest::ThreadStart {
                request_id: self.next_request_id(),
                params: ThreadStartParams {
                    cwd: Some(request.cwd.to_string_lossy().into_owned()),
                    config: mcp_config(&mcp_servers),
                    ..Default::default()
                },
            })
            .await
            .map_err(|error| format!("app server failed to create the Xkodr thread: {error}"))?;
        let session_id = response.thread.id;
        self.sessions.lock().await.insert(
            session_id.clone(),
            SessionData {
                cwd: request.cwd,
                mcp_servers,
            },
        );
        Ok(NewSessionResponse::new(session_id))
    }

    pub(crate) async fn load_session(
        &self,
        request: LoadSessionRequest,
        connection: &ConnectionTo<Client>,
    ) -> std::result::Result<LoadSessionResponse, ()> {
        if !request.cwd.is_absolute() {
            return Err(());
        }
        let mcp_servers = map_mcp_servers(request.mcp_servers).map_err(|_| ())?;
        let session_id = request.session_id.to_string();
        let response: ThreadResumeResponse = self
            .request
            .request_typed(ClientRequest::ThreadResume {
                request_id: self.next_request_id(),
                params: ThreadResumeParams {
                    thread_id: session_id.clone(),
                    cwd: Some(request.cwd.to_string_lossy().into_owned()),
                    config: mcp_config(&mcp_servers),
                    ..Default::default()
                },
            })
            .await
            .map_err(|_| ())?;
        if response.thread.id != session_id {
            return Err(());
        }
        self.sessions.lock().await.insert(
            session_id.clone(),
            SessionData {
                cwd: request.cwd,
                mcp_servers,
            },
        );
        for turn in &response.thread.turns {
            for item in &turn.items {
                events::replay_item(connection, &session_id, turn, item).map_err(|_| ())?;
            }
        }
        Ok(LoadSessionResponse::new())
    }

    pub(crate) async fn prompt(
        self: &Arc<Self>,
        request: PromptRequest,
        connection: &ConnectionTo<Client>,
    ) -> std::result::Result<PromptResponse, String> {
        let session_id = request.session_id.to_string();
        let session = self
            .sessions
            .lock()
            .await
            .get(&session_id)
            .cloned()
            .ok_or_else(|| format!("unknown Xkodr ACP session `{session_id}`"))?;
        let input = prompt_input(request.prompt)?;
        let (active, mut events_rx, mut cancel_rx) = ActivePrompt::new();
        let active = Arc::new(active);
        {
            let mut active_prompts = self.active.lock().await;
            if active_prompts.contains_key(&session_id) {
                return Err("Xkodr ACP session already has a prompt in progress".to_string());
            }
            active_prompts.insert(session_id.clone(), active.clone());
        }
        let result = self
            .run_prompt(
                &session_id,
                session,
                &input,
                &active,
                &mut events_rx,
                &mut cancel_rx,
                connection,
            )
            .await;
        self.active.lock().await.remove(&session_id);
        result
    }

    async fn run_prompt(
        &self,
        session_id: &str,
        session: SessionData,
        input: &[UserInput],
        active: &ActivePrompt,
        events_rx: &mut mpsc::UnboundedReceiver<AppEvent>,
        cancel_rx: &mut watch::Receiver<bool>,
        connection: &ConnectionTo<Client>,
    ) -> std::result::Result<PromptResponse, String> {
        let resume: ThreadResumeResponse = self
            .request
            .request_typed(ClientRequest::ThreadResume {
                request_id: self.next_request_id(),
                params: ThreadResumeParams {
                    thread_id: session_id.to_string(),
                    cwd: Some(session.cwd.to_string_lossy().into_owned()),
                    config: mcp_config(&session.mcp_servers),
                    ..Default::default()
                },
            })
            .await
            .map_err(|_| "Xkodr could not inspect the ACP session state".to_string())?;
        if resume
            .thread
            .turns
            .iter()
            .any(|turn| turn.status == TurnStatus::InProgress)
        {
            return Err(
                "Xkodr session already has an active turn; wait for it to finish before prompting"
                    .to_string(),
            );
        }

        let started: TurnStartResponse = self
            .request
            .request_typed(ClientRequest::TurnStart {
                request_id: self.next_request_id(),
                params: TurnStartParams {
                    thread_id: session_id.to_string(),
                    input: input.to_vec(),
                    cwd: Some(session.cwd.clone()),
                    ..Default::default()
                },
            })
            .await
            .map_err(|_| "Xkodr could not start the ACP prompt turn".to_string())?;
        active.set_turn_id(started.turn.id.clone());
        if *cancel_rx.borrow() {
            self.interrupt(session_id, &started.turn.id).await;
        }

        loop {
            tokio::select! {
                changed = cancel_rx.changed() => {
                    if changed.is_ok() && *cancel_rx.borrow() {
                        self.interrupt(session_id, &started.turn.id).await;
                    }
                }
                event = events_rx.recv() => {
                    let Some(event) = event else {
                        return Err("Xkodr app-server event stream closed during the ACP prompt".to_string());
                    };
                    if let Some(stop_reason) = events::send_live_update(
                        connection,
                        self,
                        session_id,
                        &started.turn.id,
                        event,
                    )
                    .await
                    {
                        return Ok(PromptResponse::new(stop_reason));
                    }
                }
            }
        }
    }

    async fn interrupt(&self, session_id: &str, turn_id: &str) {
        let _ = self
            .request
            .request_typed::<TurnInterruptResponse>(ClientRequest::TurnInterrupt {
                request_id: self.next_request_id(),
                params: TurnInterruptParams {
                    thread_id: session_id.to_string(),
                    turn_id: turn_id.to_string(),
                },
            })
            .await;
    }

    pub(crate) async fn cancel(&self, session_id: &str) {
        let active = self.active.lock().await.get(session_id).cloned();
        if let Some(active) = active {
            active.cancel_tx.send_replace(true);
            if let Some(turn_id) = active
                .turn_id
                .lock()
                .ok()
                .and_then(|turn_id| turn_id.clone())
            {
                self.interrupt(session_id, &turn_id).await;
            }
        }
        let cancelled = self
            .pending_approvals
            .lock()
            .await
            .remove(session_id)
            .unwrap_or_default();
        for request_id in cancelled {
            let _ = self.resolution_tx.send(ServerResolution {
                request_id,
                result: serde_json::json!({"decision": "cancel"}),
            });
        }
    }

    pub(crate) async fn active_for_thread(&self, thread_id: &str) -> Option<Arc<ActivePrompt>> {
        self.active.lock().await.get(thread_id).cloned()
    }

    pub(crate) async fn register_approval(&self, thread_id: &str, request_id: AppServerRequestId) {
        self.pending_approvals
            .lock()
            .await
            .entry(thread_id.to_string())
            .or_default()
            .insert(request_id);
    }

    pub(crate) async fn finish_approval(
        &self,
        thread_id: &str,
        request_id: AppServerRequestId,
        result: Value,
    ) {
        let mut approvals = self.pending_approvals.lock().await;
        let Some(thread_approvals) = approvals.get_mut(thread_id) else {
            return;
        };
        if !thread_approvals.remove(&request_id) {
            return;
        }
        if thread_approvals.is_empty() {
            approvals.remove(thread_id);
        }
        drop(approvals);
        let _ = self
            .resolution_tx
            .send(ServerResolution { request_id, result });
    }
}

fn prompt_input(prompt: Vec<ContentBlock>) -> std::result::Result<Vec<UserInput>, String> {
    let mut input = Vec::new();
    for block in prompt {
        match block {
            ContentBlock::Text(text) => input.push(UserInput::Text {
                text: text.text,
                text_elements: Vec::new(),
            }),
            ContentBlock::ResourceLink(link) => input.push(UserInput::Text {
                text: format!("{} ({})", link.name, link.uri),
                text_elements: Vec::new(),
            }),
            ContentBlock::Image(_) | ContentBlock::Audio(_) | ContentBlock::Resource(_) => {
                return Err(
                    "Xkodr ACP currently supports text and resource_link prompt content only"
                        .to_string(),
                );
            }
            _ => {
                return Err("Xkodr ACP received an unsupported prompt content block".to_string());
            }
        }
    }
    Ok(input)
}

fn map_mcp_servers(
    servers: Vec<McpServer>,
) -> std::result::Result<HashMap<String, Value>, &'static str> {
    let mut mapped = HashMap::new();
    for server in servers {
        let (name, value) = match server {
            McpServer::Stdio(server) => {
                let env = server
                    .env
                    .into_iter()
                    .map(|variable| (variable.name, Value::String(variable.value)))
                    .collect::<serde_json::Map<_, _>>();
                (
                    server.name,
                    serde_json::json!({
                        "command": server.command.to_string_lossy(),
                        "args": server.args,
                        "env": env
                    }),
                )
            }
            McpServer::Http(server) => {
                let headers = server
                    .headers
                    .into_iter()
                    .map(|header| (header.name, Value::String(header.value)))
                    .collect::<serde_json::Map<_, _>>();
                (
                    server.name,
                    serde_json::json!({
                        "url": server.url,
                        "http_headers": headers
                    }),
                )
            }
            McpServer::Sse(_) => {
                return Err("Xkodr ACP supports only stdio and HTTP MCP servers");
            }
            _ => return Err("Xkodr ACP received an unsupported MCP server transport"),
        };
        if mapped.insert(name, value).is_some() {
            return Err("ACP MCP server names must be unique");
        }
    }
    Ok(mapped)
}

fn mcp_config(mcp_servers: &HashMap<String, Value>) -> Option<HashMap<String, Value>> {
    if mcp_servers.is_empty() {
        None
    } else {
        Some(HashMap::from([(
            "mcp_servers".to_string(),
            Value::Object(mcp_servers.clone().into_iter().collect()),
        )]))
    }
}

fn event_turn_id(event: &AppEvent) -> Option<String> {
    match event {
        ServerNotification::AgentMessageDelta(event) => Some(event.turn_id.clone()),
        ServerNotification::ReasoningSummaryTextDelta(event) => Some(event.turn_id.clone()),
        ServerNotification::ReasoningTextDelta(event) => Some(event.turn_id.clone()),
        ServerNotification::PlanDelta(event) => Some(event.turn_id.clone()),
        ServerNotification::TurnPlanUpdated(event) => Some(event.turn_id.clone()),
        ServerNotification::ItemStarted(event) => Some(event.turn_id.clone()),
        ServerNotification::ItemCompleted(event) => Some(event.turn_id.clone()),
        ServerNotification::ThreadTokenUsageUpdated(event) => Some(event.turn_id.clone()),
        ServerNotification::TurnCompleted(event) => Some(event.turn.id.clone()),
        _ => None,
    }
}

pub(crate) fn event_thread_id(event: &AppEvent) -> Option<&str> {
    match event {
        ServerNotification::AgentMessageDelta(event) => Some(&event.thread_id),
        ServerNotification::ReasoningSummaryTextDelta(event) => Some(&event.thread_id),
        ServerNotification::ReasoningTextDelta(event) => Some(&event.thread_id),
        ServerNotification::PlanDelta(event) => Some(&event.thread_id),
        ServerNotification::TurnPlanUpdated(event) => Some(&event.thread_id),
        ServerNotification::ItemStarted(event) => Some(&event.thread_id),
        ServerNotification::ItemCompleted(event) => Some(&event.thread_id),
        ServerNotification::ThreadTokenUsageUpdated(event) => Some(&event.thread_id),
        ServerNotification::TurnCompleted(event) => Some(&event.thread_id),
        _ => None,
    }
}

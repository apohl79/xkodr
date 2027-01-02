//! Capability-protected loopback transport for the native session renderer.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;

use axum::Router;
use axum::extract::Path;
use axum::extract::State;
use axum::extract::WebSocketUpgrade;
use axum::extract::ws::Message;
use axum::extract::ws::WebSocket;
use axum::http::HeaderMap;
use axum::http::HeaderValue;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing::get;
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use tokio::sync::Semaphore;
use tokio::sync::mpsc;
use tokio::sync::watch;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use xkodr_app_server_protocol::JSONRPCErrorError;
use xkodr_app_server_protocol::ThreadWebUiOpenParams;
use xkodr_app_server_protocol::ThreadWebUiOpenResponse;
use xkodr_core::ThreadManager;
use xkodr_protocol::ThreadId;

use crate::error_code::internal_error;
use crate::error_code::invalid_request;
use crate::web_ui_frame::ConnectionHistory;
use crate::web_ui_frame::WebUiFrame;

#[path = "web_ui_file_search.rs"]
mod file_search;
#[path = "web_ui_inference.rs"]
mod inference;

const FRAME_LIMIT: usize = 16 * 1024 * 1024;
const INPUT_LIMIT: usize = 16 * 1024 * 1024;
const SEND_TIMEOUT: Duration = Duration::from_secs(/*secs*/ 5);
/// Hidden browsers only need activity changes promptly; the rest can wait.
const HIDDEN_FRAME_INTERVAL: Duration = Duration::from_secs(/*secs*/ 1);

pub(crate) struct WebUiServer {
    threads: Arc<ThreadManager>,
    sessions: Mutex<HashMap<ThreadId, RunningSession>>,
    shutdown: CancellationToken,
}

struct RunningSession {
    address: SocketAddr,
    browser_token: String,
    producer_token: String,
    state: Arc<SessionState>,
    created_at: Instant,
}

/// The latest producer frame with everything a newly attached browser needs.
struct SessionFrame {
    frame: WebUiFrame,
    primary_thread_id: Option<String>,
    stream: StreamState,
    /// The fields a hidden browser reports to its host, as comparable JSON.
    activity: String,
}

/// The producer's incremental stream pages, accumulated since their last reset.
#[derive(Clone, Default)]
struct StreamState {
    /// Bumped by every producer update; zero until the first one.
    version: u64,
    /// Bumped whenever the producer restarts the stream.
    epoch: u64,
    kind: serde_json::Value,
    stable: Vec<Arc<str>>,
    tail: serde_json::Value,
}

impl StreamState {
    fn apply(&mut self, mut update: serde_json::Value) {
        if update["reset"] == true {
            self.epoch += 1;
            self.stable.clear();
        }
        if let Some(pages) = update["stable"].as_array() {
            self.stable.extend(
                pages
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(Arc::from),
            );
        }
        self.kind = update["kind"].take();
        self.tail = update["tail"].take();
        self.version += 1;
    }
}

/// What one browser connection has been sent.
struct BrowserState {
    history: ConnectionHistory,
    /// Epoch, stable page count, and version of the stream last sent.
    stream: Option<(u64, usize, u64)>,
    activity: String,
    sent_at: tokio::time::Instant,
    hidden: bool,
    /// A newer frame was withheld while the browser was hidden.
    deferred: bool,
}

struct SessionState {
    thread: Arc<xkodr_core::XkodrThread>,
    threads: Arc<ThreadManager>,
    thread_id: String,
    host: String,
    origin: String,
    browser_token: String,
    producer_token: String,
    frame: watch::Sender<Option<Arc<SessionFrame>>>,
    stream: Mutex<StreamState>,
    browser_widths: Mutex<HashMap<Uuid, u16>>,
    inputs: mpsc::Sender<String>,
    input_receiver: Mutex<Option<mpsc::Receiver<String>>>,
    producer_connected: AtomicBool,
    frame_received: AtomicBool,
    connections: Arc<Semaphore>,
    shutdown: CancellationToken,
}

impl WebUiServer {
    pub(crate) fn new(threads: Arc<ThreadManager>) -> Self {
        Self {
            threads,
            sessions: Mutex::new(HashMap::new()),
            shutdown: CancellationToken::new(),
        }
    }

    pub(crate) async fn open(
        &self,
        params: ThreadWebUiOpenParams,
    ) -> Result<ThreadWebUiOpenResponse, JSONRPCErrorError> {
        let thread_id = ThreadId::from_string(&params.thread_id)
            .map_err(|_| invalid_request("invalid thread ID"))?;
        let thread = self
            .threads
            .get_thread(thread_id)
            .await
            .map_err(|_| invalid_request("web UI requires a running thread"))?;
        thread.ensure_rollout_materialized().await;
        thread
            .flush_rollout()
            .await
            .map_err(|_| internal_error("failed to persist session for browser attachment"))?;
        if self.shutdown.is_cancelled() {
            return Err(internal_error("web UI server is shutting down"));
        }
        let mut sessions = self.sessions.lock().await;
        let moved: Vec<_> = sessions
            .iter()
            .filter_map(|(owner, session)| {
                let frame = session.state.frame.borrow();
                let primary = frame.as_ref()?.primary_thread_id.as_deref()?;
                let primary = ThreadId::from_string(primary).ok()?;
                (primary != *owner).then_some((*owner, primary))
            })
            .collect();
        let moved: Vec<_> = moved
            .into_iter()
            .filter_map(|(owner, primary)| {
                sessions.remove(&owner).map(|session| (primary, session))
            })
            .collect();
        for (primary, session) in moved {
            if let Some(previous) = sessions.insert(primary, session) {
                previous.state.shutdown.cancel();
            }
        }
        if !sessions.contains_key(&thread_id) {
            if sessions.len() >= 16 {
                sessions.retain(|_, session| {
                    let in_use = session.created_at.elapsed()
                        < Duration::from_secs(/*secs*/ 30)
                        || session.state.producer_connected.load(Ordering::SeqCst)
                        || session.state.connections.available_permits() < 8;
                    if !in_use {
                        session.state.shutdown.cancel();
                    }
                    in_use
                });
            }
            if sessions.len() >= 16 {
                return Err(invalid_request("too many browser sessions"));
            }
            let listener = std::net::TcpListener::bind("127.0.0.1:0")
                .map_err(|_| internal_error("failed to bind session web UI"))?;
            listener
                .set_nonblocking(true)
                .map_err(|_| internal_error("failed to configure session web UI"))?;
            let listener = TcpListener::from_std(listener)
                .map_err(|_| internal_error("failed to start session web UI"))?;
            let address = listener
                .local_addr()
                .map_err(|_| internal_error("failed to inspect session web UI"))?;
            let browser_token = Uuid::now_v7().to_string();
            let producer_token = Uuid::now_v7().to_string();
            let (frame, _) = watch::channel(None);
            let (inputs, input_receiver) = mpsc::channel(/*buffer*/ 4);
            let state = Arc::new(SessionState {
                thread,
                threads: Arc::clone(&self.threads),
                thread_id: params.thread_id,
                host: address.to_string(),
                origin: format!("http://{address}"),
                browser_token: browser_token.clone(),
                producer_token: producer_token.clone(),
                frame,
                stream: Mutex::new(StreamState::default()),
                browser_widths: Mutex::new(HashMap::new()),
                inputs,
                input_receiver: Mutex::new(Some(input_receiver)),
                producer_connected: AtomicBool::new(false),
                frame_received: AtomicBool::new(false),
                connections: Arc::new(Semaphore::new(/*permits*/ 8)),
                shutdown: self.shutdown.child_token(),
            });
            let router = Router::new()
                .route("/", get(page))
                .route("/favicon.svg", get(favicon))
                .route("/XkodrAile-Regular.woff2", get(aile_font))
                .route("/webui.js", get(script))
                .route("/webui.css", get(styles))
                .route("/session/{token}", get(browser_upgrade))
                .route("/bridge/{token}", get(producer_upgrade))
                .route("/inference/{token}/{thread_id}", get(inference::snapshot))
                .with_state(Arc::clone(&state));
            let shutdown = state.shutdown.clone();
            tokio::spawn(async move {
                if axum::serve(listener, router)
                    .with_graceful_shutdown(shutdown.cancelled_owned())
                    .await
                    .is_err()
                {
                    tracing::warn!("session web UI server stopped");
                }
            });
            sessions.insert(
                thread_id,
                RunningSession {
                    address,
                    browser_token,
                    producer_token,
                    state,
                    created_at: Instant::now(),
                },
            );
        }
        let session = sessions
            .get(&thread_id)
            .ok_or_else(|| internal_error("session web UI was not started"))?;
        Ok(ThreadWebUiOpenResponse {
            url: format!(
                "http://{}/#capability={}",
                session.address, session.browser_token
            ),
            bridge_url: format!("ws://{}/bridge/{}", session.address, session.producer_token),
        })
    }

    pub(crate) fn shutdown(&self) {
        self.shutdown.cancel();
    }
}

async fn browser_upgrade(
    State(state): State<Arc<SessionState>>,
    Path(token): Path<String>,
    headers: HeaderMap,
    websocket: WebSocketUpgrade,
) -> Response {
    if token != state.browser_token
        || !authorized_headers(&state, &headers)
        || headers.get(header::ORIGIN).is_none()
    {
        return secured(StatusCode::FORBIDDEN.into_response());
    }
    let Ok(permit) = state.connections.clone().try_acquire_owned() else {
        return secured(StatusCode::TOO_MANY_REQUESTS.into_response());
    };
    secured(
        websocket
            .max_message_size(INPUT_LIMIT)
            .max_frame_size(INPUT_LIMIT)
            .on_upgrade(move |socket| async move {
                let _permit = permit;
                browser_socket(socket, state).await;
            }),
    )
}

async fn producer_upgrade(
    State(state): State<Arc<SessionState>>,
    Path(token): Path<String>,
    headers: HeaderMap,
    websocket: WebSocketUpgrade,
) -> Response {
    if token != state.producer_token
        || !authorized_headers(&state, &headers)
        || state
            .producer_connected
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
    {
        return secured(StatusCode::FORBIDDEN.into_response());
    }
    let reset_on_failed_upgrade = Arc::clone(&state);
    secured(
        websocket
            .max_message_size(FRAME_LIMIT)
            .max_frame_size(FRAME_LIMIT)
            .on_failed_upgrade(move |_| {
                reset_on_failed_upgrade
                    .producer_connected
                    .store(false, Ordering::SeqCst);
            })
            .on_upgrade(move |socket| producer_socket(socket, state)),
    )
}

fn authorized_headers(state: &SessionState, headers: &HeaderMap) -> bool {
    headers
        .get(header::HOST)
        .is_some_and(|host| host.as_bytes() == state.host.as_bytes())
        && headers
            .get(header::ORIGIN)
            .is_none_or(|origin| origin.as_bytes() == state.origin.as_bytes())
}

async fn producer_socket(mut socket: WebSocket, state: Arc<SessionState>) {
    let Some(mut inputs) = state.input_receiver.lock().await.take() else {
        state.producer_connected.store(false, Ordering::SeqCst);
        return;
    };
    while inputs.try_recv().is_ok() {}
    let widths = state.browser_widths.lock().await;
    if !send(&mut socket, viewport_input(&widths)).await {
        *state.input_receiver.lock().await = Some(inputs);
        state.producer_connected.store(false, Ordering::SeqCst);
        return;
    }
    drop(widths);
    let mut received = ConnectionHistory::default();
    loop {
        tokio::select! {
            _ = state.shutdown.cancelled() => break,
            input = inputs.recv() => {
                let Some(input) = input else { break };
                if !send(&mut socket, input).await { break; }
            }
            frame = socket.recv() => {
                match frame {
                    Some(Ok(Message::Text(text))) => {
                        let Ok(mut frame) = serde_json::from_str::<serde_json::Value>(&text) else { break };
                        if frame["type"] != "frame" || frame["threadId"] != state.thread_id { break; }
                        let stream = {
                            let mut stream = state.stream.lock().await;
                            if let Some(update) = frame.as_object_mut().and_then(|frame| frame.remove("stream"))
                                && !update.is_null()
                            {
                                stream.apply(update);
                            }
                            stream.clone()
                        };
                        let activity = serde_json::json!([
                            frame["turnActive"], frame["question"].is_null(), frame["title"],
                            frame["primaryThreadId"], frame["fullImage"]["requestId"],
                        ])
                        .to_string();
                        let primary_thread_id = frame["primaryThreadId"].as_str().map(str::to_owned);
                        let Some(frame) = WebUiFrame::decode(frame, &mut received) else { break };
                        state.frame_received.store(true, Ordering::SeqCst);
                        state.frame.send_replace(Some(Arc::new(SessionFrame { frame, primary_thread_id, stream, activity })));
                    }
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                    Some(Ok(Message::Binary(_) | Message::Close(_))) | Some(Err(_)) | None => break,
                }
            }
        }
    }
    state.frame.send_replace(None);
    state
        .stream
        .lock()
        .await
        .apply(serde_json::json!({"reset": true}));
    *state.input_receiver.lock().await = Some(inputs);
    state.producer_connected.store(false, Ordering::SeqCst);
}

async fn browser_socket(mut socket: WebSocket, state: Arc<SessionState>) {
    let browser_id = Uuid::new_v4();
    let mut frames = state.frame.subscribe();
    let mut browser = BrowserState {
        history: ConnectionHistory::default(),
        stream: None,
        activity: String::new(),
        sent_at: tokio::time::Instant::now(),
        hidden: false,
        deferred: false,
    };
    let initial = frames.borrow_and_update().clone();
    if !send_frame(&mut socket, initial, &mut browser).await {
        return;
    }
    loop {
        let deferred_until = if browser.hidden {
            browser.sent_at + HIDDEN_FRAME_INTERVAL
        } else {
            browser.sent_at
        };
        tokio::select! {
            _ = state.shutdown.cancelled() => break,
            changed = frames.changed() => {
                if changed.is_err() { break; }
                let frame = frames.borrow_and_update().clone();
                if browser.hidden
                    && browser.sent_at.elapsed() < HIDDEN_FRAME_INTERVAL
                    && frame.as_ref().is_some_and(|frame| frame.activity == browser.activity)
                {
                    browser.deferred = true;
                    continue;
                }
                if !send_frame(&mut socket, frame, &mut browser).await { break; }
            }
            _ = tokio::time::sleep_until(deferred_until), if browser.deferred => {
                let frame = frames.borrow_and_update().clone();
                if !send_frame(&mut socket, frame, &mut browser).await { break; }
            }
            input = socket.recv() => {
                match input {
                    Some(Ok(Message::Text(text))) => {
                        let Ok(input) = serde_json::from_str::<serde_json::Value>(&text) else { break };
                        if input["type"] == "fileSearch" {
                            let (Some(query), Some(request_id)) = (input["query"].as_str(), input["requestId"].as_u64()) else { break };
                            if query.len() > 1024 { break; }
                            let cancellation = Arc::new(AtomicBool::new(false));
                            let config = state.thread.config().await;
                            let search = file_search::search(
                                query.to_owned(), config.cwd.to_path_buf(), Arc::clone(&cancellation),
                            );
                            let matches = timeout(Duration::from_secs(/*secs*/ 2), search).await.unwrap_or_default();
                            cancellation.store(true, Ordering::Relaxed);
                            if !send(&mut socket, serde_json::json!({"type": "fileSearch", "requestId": request_id, "matches": matches}).to_string()).await { break; }
                            continue;
                        }
                        if input["type"] == "visibility" {
                            browser.hidden = input["hidden"] == true;
                            continue;
                        }
                        let valid = matches!(input["type"].as_str(), Some("key" | "paste" | "image" | "imageRequest" | "attachmentImageRequest" | "file" | "history" | "draft" | "removeImage" | "settings" | "routingTable" | "refreshModels" | "refreshAccounts" | "selectAccount" | "clearSessionAccount" | "question" | "resize" | "recallScheduledPrompt" | "recallQueuedPrompt"));
                        if !valid || !state.producer_connected.load(Ordering::SeqCst) { break; }
                        if input["type"] == "key"
                            && !input["browserProviderId"].is_null()
                            && !input["browserProviderId"].as_str().is_some_and(|id| Uuid::parse_str(id).is_ok())
                        {
                            break;
                        }
                        if input["type"] == "selectAccount"
                            && (!input["providerId"].as_str().is_some_and(|id| !id.is_empty() && id.len() <= 128)
                                || !input["accountId"].as_str().is_some_and(|id| !id.is_empty() && id.len() <= 1024)
                                || !matches!(input["kind"].as_str(), Some("apiKey" | "oauth"))
                                || !(input.get("scope").is_none() || matches!(input["scope"].as_str(), Some("session" | "shared"))))
                        {
                            break;
                        }
                        if input["type"] == "clearSessionAccount"
                            && !input["providerId"].as_str().is_some_and(|id| !id.is_empty() && id.len() <= 128)
                        {
                            break;
                        }
                        if input["type"] == "resize" {
                            let Some(width) = input["width"].as_u64() else { break };
                            let mut widths = state.browser_widths.lock().await;
                            widths.insert(browser_id, width.clamp(20, 400) as u16);
                            if !matches!(timeout(SEND_TIMEOUT, state.inputs.send(viewport_input(&widths))).await, Ok(Ok(()))) { break; }
                            continue;
                        }
                        if !matches!(timeout(SEND_TIMEOUT, state.inputs.send(text.to_string())).await, Ok(Ok(()))) { break; }
                    }
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                    Some(Ok(Message::Binary(_) | Message::Close(_))) | Some(Err(_)) | None => break,
                }
            }
        }
    }
    let mut widths = state.browser_widths.lock().await;
    if widths.remove(&browser_id).is_some() {
        let _ = timeout(SEND_TIMEOUT, state.inputs.send(viewport_input(&widths))).await;
    }
}

fn viewport_input(widths: &HashMap<Uuid, u16>) -> String {
    let mut widths: Vec<_> = widths.values().copied().collect();
    widths.sort_unstable();
    widths.dedup();
    serde_json::json!({"type": "viewports", "widths": widths}).to_string()
}

/// Sends the frame as a delta against what this browser already holds.
async fn send_frame(
    socket: &mut WebSocket,
    frame: Option<Arc<SessionFrame>>,
    browser: &mut BrowserState,
) -> bool {
    browser.deferred = false;
    browser.sent_at = tokio::time::Instant::now();
    let Some(frame) = frame else {
        return send(socket, "{\"type\":\"disconnected\"}".to_string()).await;
    };
    let stream = &frame.stream;
    let sent_pages = browser
        .stream
        .and_then(|(epoch, pages, _)| (epoch == stream.epoch).then_some(pages));
    let update = if stream.version == 0
        || browser.stream == Some((stream.epoch, stream.stable.len(), stream.version))
    {
        serde_json::Value::Null
    } else {
        serde_json::json!({
            "reset": sent_pages.is_none(),
            "kind": stream.kind,
            "stable": stream.stable[sent_pages.unwrap_or(0).min(stream.stable.len())..],
            "tail": stream.tail,
        })
    };
    browser.stream = Some((stream.epoch, stream.stable.len(), stream.version));
    browser.activity.clone_from(&frame.activity);
    let text = frame.frame.encode(&mut browser.history);
    let text = text.strip_prefix('{').unwrap_or("}");
    send(socket, format!("{{\"stream\":{update},{text}")).await
}

async fn send(socket: &mut WebSocket, text: String) -> bool {
    matches!(
        timeout(SEND_TIMEOUT, socket.send(Message::Text(text.into()))).await,
        Ok(Ok(()))
    )
}

async fn page(State(state): State<Arc<SessionState>>) -> Response {
    let mut response = asset(
        include_str!("web_ui_assets/index.html"),
        "text/html; charset=utf-8",
    );
    response.headers_mut().insert(
        "x-xkodr-producer-connected",
        HeaderValue::from_static(if state.producer_connected.load(Ordering::SeqCst) {
            "true"
        } else {
            "false"
        }),
    );
    response
}

async fn favicon() -> Response {
    asset(include_str!("web_ui_assets/favicon.svg"), "image/svg+xml")
}

async fn aile_font() -> Response {
    asset(
        axum::body::Body::from(&include_bytes!("web_ui_assets/XkodrAile-Regular.woff2")[..]),
        "font/woff2",
    )
}

async fn script() -> Response {
    asset(
        concat!(
            include_str!("web_ui_assets/katex.min.js"),
            "\n",
            include_str!("web_ui_assets/math.js"),
            "\n",
            include_str!("web_ui_assets/question.js"),
            "\n",
            include_str!("web_ui_assets/prompt-markdown.js"),
            "\n",
            include_str!("web_ui_assets/prompt-undo.js"),
            "\n",
            include_str!("web_ui_assets/webui.js"),
            "\n",
            include_str!("web_ui_assets/plugin-composer.js"),
            "\n",
            include_str!("web_ui_assets/voice-response.js"),
            "\n",
            include_str!("web_ui_assets/voice.js")
        ),
        "text/javascript; charset=utf-8",
    )
}

async fn styles() -> Response {
    asset(
        include_str!("web_ui_assets/webui.css"),
        "text/css; charset=utf-8",
    )
}

fn asset(body: impl IntoResponse, content_type: &'static str) -> Response {
    let mut response = body.into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    secured(response)
}

fn secured(response: impl IntoResponse) -> Response {
    let mut response = response.into_response();
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(
        "default-src 'none'; base-uri 'none'; connect-src 'self'; img-src 'self' data:; font-src 'self'; object-src blob: data:; form-action 'none'; frame-ancestors 'none'; script-src 'self'; style-src 'self'; style-src-attr 'unsafe-inline'",
    ));
    response
}

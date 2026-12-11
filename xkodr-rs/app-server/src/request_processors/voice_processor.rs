use super::*;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::Value as JsonValue;
use std::io::BufRead;
use std::io::BufReader;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::process::Child;
use std::process::ChildStdin;
use std::process::ChildStdout;
use std::process::Command;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::TryLockError;
use std::sync::mpsc;
use std::time::Duration;
use std::time::Instant;
use xkodr_app_server_protocol::ThreadVoiceEndOfUtteranceParams;
use xkodr_app_server_protocol::ThreadVoiceEndOfUtteranceResponse;
use xkodr_app_server_protocol::ThreadVoiceLiveSessionParams;
use xkodr_app_server_protocol::ThreadVoiceLiveSessionResponse;
use xkodr_app_server_protocol::ThreadVoiceProvider;
use xkodr_app_server_protocol::ThreadVoiceStatusParams;
use xkodr_app_server_protocol::ThreadVoiceStatusResponse;
use xkodr_app_server_protocol::ThreadVoiceSynthesizeParams;
use xkodr_app_server_protocol::ThreadVoiceSynthesizeResponse;
use xkodr_app_server_protocol::ThreadVoiceTranscribeParams;
use xkodr_app_server_protocol::ThreadVoiceTranscribeResponse;
use xkodr_http_client::ClientRouteClass;
use xkodr_install_context::InstallContext;
use xkodr_login::ProviderCredentialStore;
use xkodr_login::XkodrAuth;

const MAX_INPUT_AUDIO_BYTES: usize = 1_000_000;
const MAX_TTS_TEXT_BYTES: usize = 1200;
const MAX_TTS_AUDIO_BYTES: usize = 2_800_000;
const MAX_LIVE_SDP_BYTES: usize = 24 * 1024;
const LIVE_SESSIONS_ENDPOINT: &str = "https://api.openai.com/v1/live/sessions";
const DEEPGRAM_LISTEN_ENDPOINT: &str = "https://api.deepgram.com/v1/listen";
const DEEPGRAM_SPEAK_ENDPOINT: &str = "https://api.deepgram.com/v1/speak";
const MAX_WORKER_REQUEST_BYTES: usize = 1_500_000;
const MAX_WORKER_RESPONSE_BYTES: usize = 4_000_000;
const VOICE_WORKER_OPERATION_TIMEOUT: Duration = Duration::from_secs(240);
const VOICE_WORKER_LOCK_POLL_INTERVAL: Duration = Duration::from_millis(25);

#[derive(Clone)]
pub(crate) struct VoiceRequestProcessor {
    auth_manager: Arc<AuthManager>,
    provider_credentials: ProviderCredentialStore,
    thread_manager: Arc<ThreadManager>,
    config: Arc<Config>,
    runtime: Result<VoiceRuntime, String>,
    worker: Arc<Mutex<Option<VoiceWorker>>>,
    end_of_utterance_worker: Arc<Mutex<Option<VoiceWorker>>>,
}

#[derive(Clone)]
struct VoiceRuntime {
    python: PathBuf,
    site_packages: PathBuf,
}

struct VoiceWorker {
    child: Arc<Mutex<Child>>,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl VoiceRequestProcessor {
    pub(crate) fn new(
        auth_manager: Arc<AuthManager>,
        thread_manager: Arc<ThreadManager>,
        config: Arc<Config>,
    ) -> Self {
        Self {
            provider_credentials: auth_manager.provider_credentials(),
            auth_manager,
            thread_manager,
            config,
            runtime: voice_runtime(),
            worker: Arc::new(Mutex::new(None)),
            end_of_utterance_worker: Arc::new(Mutex::new(None)),
        }
    }

    #[tracing::instrument(skip_all)]
    pub(crate) async fn status(
        &self,
        params: ThreadVoiceStatusParams,
    ) -> Result<ThreadVoiceStatusResponse, JSONRPCErrorError> {
        self.ensure_thread(&params.thread_id).await?;
        let auth = self.auth_manager.auth().await;
        let live_available = auth.as_ref().and_then(XkodrAuth::api_key).is_some();
        let unavailable_reason = if let Err(reason) = &self.runtime {
            Some(reason.clone())
        } else {
            self.worker_request(serde_json::json!({"action": "status"}))
                .await
                .err()
                .map(|error| {
                    format!(
                        "The host speech runtime could not start: {}. Reinstall or update Xkodr on the host.",
                        error.message
                    )
                })
        };
        let deepgram_key = self.deepgram_api_key();
        let deepgram_unavailable_reason = match deepgram_key {
            Ok(Some(_)) => unavailable_reason.clone(),
            Ok(None) => Some("Configure a Deepgram API key in /model-manager on the connected host, or set DEEPGRAM_API_KEY.".to_string()),
            Err(_) => Some("Deepgram is unavailable because its API key could not be read from the host credential store.".to_string()),
        };
        let deepgram_available = deepgram_unavailable_reason.is_none();
        Ok(ThreadVoiceStatusResponse {
            available: unavailable_reason.is_none(),
            unavailable_reason,
            live_available,
            live_unavailable_reason: (!live_available).then(|| {
                "GPT-Live requires an OpenAI API key configured on the host; OAuth alone is not supported.".to_string()
            }),
            deepgram_available,
            deepgram_unavailable_reason,
            voices: voice_catalog::voices(live_available, deepgram_available),
        })
    }

    #[tracing::instrument(skip_all)]
    pub(crate) async fn live_session(
        &self,
        params: ThreadVoiceLiveSessionParams,
    ) -> Result<ThreadVoiceLiveSessionResponse, JSONRPCErrorError> {
        self.ensure_thread(&params.thread_id).await?;
        let voice = voice_catalog::live_voice(params.voice.as_deref())?;
        if params.sdp.len() > MAX_LIVE_SDP_BYTES || !params.sdp.trim_start().starts_with("v=0") {
            return Err(invalid_request(
                "GPT-Live SDP offer is invalid or too large",
            ));
        }

        let api_key = self
            .auth_manager
            .auth()
            .await
            .as_ref()
            .and_then(XkodrAuth::api_key)
            .map(str::to_owned)
            .ok_or_else(|| {
                invalid_request(
                    "GPT-Live requires an OpenAI API key configured on the host; OAuth alone is not supported.",
                )
            })?;
        let client = self
            .config
            .http_client_factory()
            .build_client_without_request_logging(LIVE_SESSIONS_ENDPOINT, ClientRouteClass::Api)
            .map_err(|_| internal_error("could not prepare the GPT-Live connection"))?;
        let request = serde_json::json!({
            "session": {
                "model": "gpt-live-1.1",
                "audio": { "output": { "voice": voice } },
                "instructions": "You are Xkodr's voice interface. For every user turn, delegate the request to the Xkodr assistant and wait for its result before responding. Do not answer the user's request yourself. Speak concisely using the result returned by Xkodr.",
                "delegation": { "type": "client", "acknowledgement_delay_ms": 800 },
            },
            "transport": {
                "type": "webrtc",
                "sdp": params.sdp,
            },
        });
        let response = client
            .post(LIVE_SESSIONS_ENDPOINT)
            .bearer_auth(api_key)
            .timeout(Duration::from_secs(30))
            .json(&request)
            .send()
            .await
            .map_err(|_| internal_error("GPT-Live session request failed"))?;
        let status = response.status();
        if !status.is_success() {
            return Err(internal_error(format!(
                "GPT-Live session request failed with HTTP {status}"
            )));
        }
        let body = response
            .bytes()
            .await
            .map_err(|_| internal_error("GPT-Live returned an invalid session response"))?;
        if body.len() > MAX_LIVE_SDP_BYTES * 2 {
            return Err(internal_error("GPT-Live session response is too large"));
        }
        let response: JsonValue = serde_json::from_slice(&body)
            .map_err(|_| internal_error("GPT-Live returned an invalid session response"))?;
        let sdp = response
            .get("transport")
            .and_then(|transport| transport.get("sdp"))
            .and_then(JsonValue::as_str)
            .filter(|sdp| sdp.len() <= MAX_LIVE_SDP_BYTES && sdp.trim_start().starts_with("v=0"))
            .ok_or_else(|| internal_error("GPT-Live returned an invalid SDP answer"))?;
        Ok(ThreadVoiceLiveSessionResponse {
            sdp: sdp.to_string(),
        })
    }

    #[tracing::instrument(skip_all)]
    pub(crate) async fn transcribe(
        &self,
        params: ThreadVoiceTranscribeParams,
    ) -> Result<ThreadVoiceTranscribeResponse, JSONRPCErrorError> {
        self.require_voice_available(&params.thread_id).await?;
        if params.audio_base64.len() > MAX_INPUT_AUDIO_BYTES.div_ceil(3) * 4 {
            return Err(invalid_request("voice recording is too large"));
        }
        let audio = STANDARD
            .decode(&params.audio_base64)
            .map_err(|_| invalid_request("voice recording is not valid base64"))?;
        if audio.is_empty() || audio.len() > MAX_INPUT_AUDIO_BYTES {
            return Err(invalid_request("voice recording size is invalid"));
        }
        if matches!(
            params.provider.as_ref(),
            Some(ThreadVoiceProvider::Deepgram)
        ) {
            self.require_voice_available(&params.thread_id).await?;
            let locale = if params.locale.eq_ignore_ascii_case("auto") {
                "auto"
            } else {
                normalize_locale(&params.locale)
            };
            return self.deepgram_transcribe(&audio, locale).await;
        }
        if matches!(params.provider.as_ref(), Some(ThreadVoiceProvider::Live)) {
            return Err(invalid_request(
                "GPT-Live does not use transcription requests",
            ));
        }
        let response = self
            .worker_request(serde_json::json!({
                "action": "transcribe",
                "audioBase64": params.audio_base64,
                "locale": if params.locale.is_empty() || params.locale.eq_ignore_ascii_case("auto") {
                    "auto"
                } else {
                    normalize_locale(&params.locale)
                },
            }))
            .await?;
        let text = response
            .get("text")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| internal_error("local speech recognition returned invalid text"))?;
        Ok(ThreadVoiceTranscribeResponse {
            text: text.to_string(),
            language: response
                .get("language")
                .and_then(JsonValue::as_str)
                .map(str::to_string),
        })
    }

    #[tracing::instrument(skip_all)]
    pub(crate) async fn end_of_utterance(
        &self,
        params: ThreadVoiceEndOfUtteranceParams,
    ) -> Result<ThreadVoiceEndOfUtteranceResponse, JSONRPCErrorError> {
        self.require_voice_available(&params.thread_id).await?;
        let threshold = params.confidence_threshold.unwrap_or(0.95);
        if !threshold.is_finite() || !(0.0..=1.0).contains(&threshold) {
            return Err(invalid_request(
                "voice confidence threshold must be between 0 and 1",
            ));
        }
        if params.audio_base64.is_empty()
            || params.audio_base64.len() > MAX_INPUT_AUDIO_BYTES.div_ceil(3) * 4
        {
            return Err(invalid_request("voice recording is empty or too large"));
        }
        let response = self
            .worker_request(serde_json::json!({
                "action": "endOfUtterance",
                "audioBase64": params.audio_base64,
                "confidenceThreshold": threshold,
            }))
            .await?;
        let probability = response
            .get("probability")
            .and_then(JsonValue::as_f64)
            .filter(|value| (0.0..=1.0).contains(value))
            .ok_or_else(|| internal_error("local turn detection returned invalid probability"))?;
        Ok(ThreadVoiceEndOfUtteranceResponse {
            probability,
            end_of_utterance: probability >= threshold,
        })
    }

    #[tracing::instrument(skip_all)]
    pub(crate) async fn synthesize(
        &self,
        params: ThreadVoiceSynthesizeParams,
    ) -> Result<ThreadVoiceSynthesizeResponse, JSONRPCErrorError> {
        self.require_voice_available(&params.thread_id).await?;
        let is_deepgram = matches!(
            params.provider.as_ref(),
            Some(ThreadVoiceProvider::Deepgram)
        );
        let locale = match params.provider.as_ref() {
            Some(ThreadVoiceProvider::Deepgram) => match params.voice.as_deref() {
                Some(voice) => voice_catalog::deepgram_voice_locale(voice)?,
                None => normalize_locale(&params.locale),
            },
            Some(ThreadVoiceProvider::Live) => {
                return Err(invalid_request("GPT-Live does not use synthesis requests"));
            }
            Some(ThreadVoiceProvider::Local) | None => match params.voice.as_deref() {
                Some(voice) => voice_catalog::local_voice_locale(voice)?,
                None => normalize_locale(&params.locale),
            },
        };
        if params.text.trim().is_empty() || params.text.len() > MAX_TTS_TEXT_BYTES {
            return Err(invalid_request(
                "speech text must contain 1–1200 UTF-8 bytes",
            ));
        }
        if is_deepgram {
            self.require_voice_available(&params.thread_id).await?;
            return self
                .deepgram_synthesize(&params.text, &locale, params.voice.as_deref())
                .await;
        }
        let response = self
            .worker_request(serde_json::json!({
                "action": "synthesize",
                "text": params.text,
                "locale": locale,
            }))
            .await?;
        let audio_base64 = response
            .get("audioBase64")
            .and_then(JsonValue::as_str)
            .filter(|audio| !audio.is_empty())
            .ok_or_else(|| internal_error("local speech synthesis returned no audio"))?;
        Ok(ThreadVoiceSynthesizeResponse {
            audio_base64: audio_base64.to_string(),
        })
    }

    async fn deepgram_transcribe(
        &self,
        audio: &[u8],
        locale: &str,
    ) -> Result<ThreadVoiceTranscribeResponse, JSONRPCErrorError> {
        let api_key = self.deepgram_api_key()?.ok_or_else(|| {
            invalid_request(
                "Configure a Deepgram API key in /model-manager on the connected host, or set DEEPGRAM_API_KEY.",
            )
        })?;
        let endpoint = if locale.eq_ignore_ascii_case("auto") {
            format!(
                "{DEEPGRAM_LISTEN_ENDPOINT}?model=nova-3-general&smart_format=true&detect_language=true"
            )
        } else {
            format!("{DEEPGRAM_LISTEN_ENDPOINT}?model=nova-3&smart_format=true&language={locale}")
        };
        let client = self
            .config
            .http_client_factory()
            .build_client_without_request_logging(&endpoint, ClientRouteClass::Api)
            .map_err(|_| internal_error("could not prepare the Deepgram connection"))?;
        let response = client
            .post(&endpoint)
            .header("Authorization", format!("Token {api_key}"))
            .header("Content-Type", "audio/wav")
            .timeout(Duration::from_secs(30))
            .body(audio.to_vec())
            .send()
            .await
            .map_err(|_| internal_error("Deepgram transcription request failed"))?;
        let status = response.status();
        if !status.is_success() {
            return Err(internal_error(format!(
                "Deepgram transcription request failed with HTTP {status}"
            )));
        }
        let body = response
            .bytes()
            .await
            .map_err(|_| internal_error("Deepgram returned an invalid transcription response"))?;
        if body.len() > MAX_INPUT_AUDIO_BYTES {
            return Err(internal_error(
                "Deepgram transcription response is too large",
            ));
        }
        let response: JsonValue = serde_json::from_slice(&body)
            .map_err(|_| internal_error("Deepgram returned an invalid transcription response"))?;
        let channel = response.pointer("/results/channels/0");
        let text = channel
            .and_then(|channel| channel.pointer("/alternatives/0/transcript"))
            .and_then(JsonValue::as_str)
            .ok_or_else(|| internal_error("Deepgram returned no transcription"))?;
        Ok(ThreadVoiceTranscribeResponse {
            text: text.to_string(),
            language: channel
                .and_then(|channel| channel.get("detected_language"))
                .and_then(JsonValue::as_str)
                .map(str::to_string),
        })
    }

    async fn deepgram_synthesize(
        &self,
        text: &str,
        locale: &str,
        voice: Option<&str>,
    ) -> Result<ThreadVoiceSynthesizeResponse, JSONRPCErrorError> {
        let api_key = self.deepgram_api_key()?.ok_or_else(|| {
            invalid_request(
                "Configure a Deepgram API key in /model-manager on the connected host, or set DEEPGRAM_API_KEY.",
            )
        })?;
        let model = voice_catalog::deepgram_voice(voice, locale)?;
        let endpoint =
            format!("{DEEPGRAM_SPEAK_ENDPOINT}?model={model}&container=wav&sample_rate=24000");
        let client = self
            .config
            .http_client_factory()
            .build_client_without_request_logging(&endpoint, ClientRouteClass::Api)
            .map_err(|_| internal_error("could not prepare the Deepgram connection"))?;
        let response = client
            .post(&endpoint)
            .header("Authorization", format!("Token {api_key}"))
            .header("Content-Type", "application/json")
            .timeout(Duration::from_secs(60))
            .json(&serde_json::json!({ "text": text }))
            .send()
            .await
            .map_err(|_| internal_error("Deepgram synthesis request failed"))?;
        let status = response.status();
        if !status.is_success() {
            return Err(internal_error(format!(
                "Deepgram synthesis request failed with HTTP {status}"
            )));
        }
        let audio = response
            .bytes()
            .await
            .map_err(|_| internal_error("Deepgram returned invalid audio"))?;
        if audio.is_empty() || audio.len() > MAX_TTS_AUDIO_BYTES {
            return Err(internal_error("Deepgram audio response size is invalid"));
        }
        Ok(ThreadVoiceSynthesizeResponse {
            audio_base64: STANDARD.encode(audio),
        })
    }

    async fn require_voice_available(&self, thread_id: &str) -> Result<(), JSONRPCErrorError> {
        self.ensure_thread(thread_id).await?;
        self.runtime
            .as_ref()
            .map_err(|reason| invalid_request(reason.clone()))?;
        Ok(())
    }

    async fn ensure_thread(&self, thread_id: &str) -> Result<(), JSONRPCErrorError> {
        let thread_id =
            ThreadId::from_string(thread_id).map_err(|_| invalid_request("invalid thread id"))?;
        self.thread_manager
            .get_thread(thread_id)
            .await
            .map_err(|_| invalid_request("thread not found"))?;
        Ok(())
    }

    async fn worker_request(&self, request: JsonValue) -> Result<JsonValue, JSONRPCErrorError> {
        let runtime = self.runtime.clone().map_err(invalid_request)?;
        let xkodr_home = self.config.xkodr_home.to_path_buf();
        let worker_state = Arc::clone(if request["action"] == "endOfUtterance" {
            &self.end_of_utterance_worker
        } else {
            &self.worker
        });
        let response = tokio::task::spawn_blocking(move || {
            let deadline = Instant::now() + VOICE_WORKER_OPERATION_TIMEOUT;
            let mut worker = loop {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err("timed out waiting for the local speech worker".to_string());
                }
                match worker_state.try_lock() {
                    Ok(worker) => break worker,
                    Err(TryLockError::WouldBlock) => {
                        std::thread::sleep(remaining.min(VOICE_WORKER_LOCK_POLL_INTERVAL));
                    }
                    Err(TryLockError::Poisoned(_)) => {
                        return Err("local speech worker lock was poisoned".to_string());
                    }
                }
            };
            if worker.as_mut().is_some_and(|worker| {
                let mut child = worker
                    .child
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                !matches!(child.try_wait(), Ok(None))
            }) {
                *worker = None;
            }
            if worker.is_none() {
                *worker = Some(VoiceWorker::start(&runtime, &xkodr_home)?);
            }
            let active_worker = worker
                .as_mut()
                .ok_or_else(|| "local speech worker could not be started".to_string())?;
            let child = Arc::clone(&active_worker.child);
            let (finished_sender, finished_receiver) = mpsc::channel();
            let deadline_monitor = std::thread::Builder::new()
                .name("xkodr-voice-deadline".to_string())
                .spawn(move || {
                    if matches!(
                        finished_receiver
                            .recv_timeout(deadline.saturating_duration_since(Instant::now())),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ) {
                        terminate_voice_worker(&child);
                        true
                    } else {
                        false
                    }
                })
                .map_err(|error| {
                    format!("could not start local speech deadline monitor: {error}")
                })?;
            let response = active_worker.request(&request);
            let _ = finished_sender.send(());
            let timed_out = deadline_monitor
                .join()
                .map_err(|_| "local speech deadline monitor failed".to_string())?;
            if timed_out {
                *worker = None;
                Err("local speech worker operation exceeded its 240-second deadline".to_string())
            } else {
                response
            }
        })
        .await
        .map_err(|_| internal_error("local speech worker task failed"))?
        .map_err(internal_error)?;
        if response.get("ok").and_then(JsonValue::as_bool) != Some(true) {
            let message = response
                .get("error")
                .and_then(JsonValue::as_str)
                .unwrap_or("local speech processing failed");
            return Err(internal_error(message.to_string()));
        }
        Ok(response)
    }
}

impl VoiceRequestProcessor {
    fn deepgram_api_key(&self) -> Result<Option<String>, JSONRPCErrorError> {
        let stored_key = self
            .provider_credentials
            .deepgram_voice_api_key()
            .map_err(|error| internal_error(format!("failed to read Deepgram API key: {error}")))?;
        Ok(stored_key.filter(|key| !key.trim().is_empty()).or_else(|| {
            std::env::var("DEEPGRAM_API_KEY")
                .ok()
                .filter(|key| !key.trim().is_empty())
        }))
    }
}

impl VoiceWorker {
    fn start(runtime: &VoiceRuntime, xkodr_home: &Path) -> Result<Self, String> {
        let mut child = Command::new(&runtime.python)
            .arg("-s")
            .arg("-B")
            .arg("-c")
            .arg(include_str!("voice_worker.py"))
            .env("XKODR_HOME", xkodr_home)
            .env("PYTHONPATH", &runtime.site_packages)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("could not start local speech runtime: {error}"))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "local speech worker input is unavailable".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "local speech worker output is unavailable".to_string())?;
        Ok(Self {
            child: Arc::new(Mutex::new(child)),
            stdin,
            stdout: BufReader::new(stdout),
        })
    }

    fn request(&mut self, request: &JsonValue) -> Result<JsonValue, String> {
        let mut encoded = serde_json::to_vec(request)
            .map_err(|error| format!("could not encode local speech request: {error}"))?;
        if encoded.len() > MAX_WORKER_REQUEST_BYTES {
            return Err("local speech request exceeds the size limit".to_string());
        }
        encoded.push(b'\n');
        self.stdin
            .write_all(&encoded)
            .and_then(|()| self.stdin.flush())
            .map_err(|error| format!("could not send request to local speech worker: {error}"))?;

        let mut response = Vec::new();
        loop {
            let available = self
                .stdout
                .fill_buf()
                .map_err(|error| format!("could not read local speech worker response: {error}"))?;
            if available.is_empty() {
                break;
            }
            let count = available
                .iter()
                .position(|byte| *byte == b'\n')
                .map_or(available.len(), |index| index + 1);
            if response.len().saturating_add(count) > MAX_WORKER_RESPONSE_BYTES {
                return Err("local speech worker response exceeds the size limit".to_string());
            }
            let complete = available[count - 1] == b'\n';
            response.extend_from_slice(&available[..count]);
            self.stdout.consume(count);
            if complete {
                break;
            }
        }
        if response.last() == Some(&b'\n') {
            response.pop();
        }
        if response.is_empty() || response.len() > MAX_WORKER_RESPONSE_BYTES {
            return Err("local speech worker response is empty or too large".to_string());
        }
        serde_json::from_slice(&response)
            .map_err(|error| format!("local speech worker returned invalid JSON: {error}"))
    }
}

impl Drop for VoiceWorker {
    fn drop(&mut self) {
        terminate_voice_worker(&self.child);
    }
}

fn terminate_voice_worker(child: &Mutex<Child>) {
    let mut child = child
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if child.try_wait().ok().flatten().is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn voice_runtime() -> Result<VoiceRuntime, String> {
    let install = InstallContext::current();
    let missing_runtime =
        "The host speech runtime is missing or incomplete. Reinstall or update Xkodr on the host.";
    let manifest = install
        .bundled_resource("model-router/runtime/model-router-runtime.json")
        .ok_or_else(|| missing_runtime.to_string())?
        .into_path_buf();
    let root = manifest
        .parent()
        .ok_or_else(|| missing_runtime.to_string())?;
    let python = if cfg!(windows) {
        root.join("python").join("python.exe")
    } else {
        install
            .bundled_resource("remote-agent/runtime/python/bin/python3")
            .map_or_else(
                || root.join("python").join("bin").join("python3"),
                PathBuf::from,
            )
    };
    let site_packages = root.join("site-packages");
    if !python.is_file() || !site_packages.join("sherpa_onnx/__init__.py").is_file() {
        return Err(missing_runtime.to_string());
    }
    Ok(VoiceRuntime {
        python,
        site_packages,
    })
}

fn normalize_locale(locale: &str) -> &'static str {
    if locale.to_ascii_lowercase().starts_with("de") {
        "de"
    } else {
        "en"
    }
}

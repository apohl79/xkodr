//! Shared retry and transport fallback decisions for Responses requests.

use std::time::Duration;

use crate::client::ModelClientSession;
use crate::session::session::Session;
use crate::session::turn_context::TurnContext;
use crate::util::backoff;
use tracing::warn;
use xkodr_protocol::error::XkodrErr;
use xkodr_protocol::protocol::EventMsg;
use xkodr_protocol::protocol::WarningEvent;

#[derive(Debug, Clone, Copy)]
pub(crate) enum ResponsesStreamRequest {
    Sampling,
    RemoteCompactionV2,
}

/// Handles a retryable stream error and returns `Ok(())` when the caller should
/// retry the request loop.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn handle_retryable_response_stream_error(
    retries: &mut u64,
    network_retries: &mut u64,
    max_retries: u64,
    err: XkodrErr,
    client_session: &mut ModelClientSession,
    sess: &Session,
    turn_context: &TurnContext,
    request: ResponsesStreamRequest,
) -> Result<(), XkodrErr> {
    if matches!(err, XkodrErr::NetworkDisconnected(_)) {
        wait_for_network_retry(sess, turn_context, network_retries, err).await;
        return Ok(());
    }

    if *retries >= max_retries
        && client_session.try_switch_fallback_transport(
            &turn_context.session_telemetry,
            &turn_context.model_info,
        )
    {
        sess.send_event(
            turn_context,
            EventMsg::Warning(WarningEvent {
                message: format!("Falling back from WebSockets to HTTPS transport. {err:#}"),
            }),
        )
        .await;
        *retries = 0;
        return Ok(());
    }

    if *retries < max_retries {
        *retries += 1;
        let retry_count = *retries;
        let delay = match &err {
            XkodrErr::ServerOverloaded => Duration::from_secs(10),
            XkodrErr::Stream(_, requested_delay) => {
                requested_delay.unwrap_or_else(|| backoff(retry_count))
            }
            _ => backoff(retry_count),
        };
        log_retry(request, turn_context, &err, retry_count, max_retries, delay);

        // In release builds, hide the first websocket retry notification to reduce noisy
        // transient reconnect messages. In debug builds, keep full visibility for diagnosis.
        let report_error = matches!(err, XkodrErr::ServerOverloaded)
            || retry_count > 1
            || cfg!(debug_assertions)
            || !sess
                .services
                .model_client
                .load()
                .responses_websocket_enabled();
        if report_error {
            // Surface retry information to any UI/front-end so the user understands what is
            // happening instead of staring at a seemingly frozen screen.
            let message = if matches!(err, XkodrErr::ServerOverloaded) {
                format!(
                    "Model capacity error. Retrying in 10 seconds... {retry_count}/{max_retries}"
                )
            } else {
                format!("Reconnecting... {retry_count}/{max_retries}")
            };
            sess.notify_stream_error(turn_context, message, err).await;
        }
        tokio::time::sleep(delay).await;
        return Ok(());
    }

    Err(err)
}

/// Waits before retrying a disconnected network request: the first retry is
/// immediate, then 10s, 20s, and 30s (capped) for later attempts.
pub(crate) async fn wait_for_network_retry(
    sess: &Session,
    turn_context: &TurnContext,
    network_retries: &mut u64,
    err: XkodrErr,
) {
    let delay = Duration::from_secs((*network_retries).min(3) * 10);
    *network_retries += 1;
    let message = if delay.is_zero() {
        "Network disconnected. Retrying...".to_string()
    } else {
        format!(
            "Network disconnected. Retrying in {} seconds...",
            delay.as_secs()
        )
    };
    sess.notify_stream_error(turn_context, message, err).await;
    tokio::time::sleep(delay).await;
}

fn log_retry(
    request: ResponsesStreamRequest,
    turn_context: &TurnContext,
    err: &XkodrErr,
    retries: u64,
    max_retries: u64,
    delay: Duration,
) {
    match request {
        ResponsesStreamRequest::Sampling => {
            warn!(
                turn_id = %turn_context.sub_id,
                retries,
                max_retries,
                sampling_error = %err,
                "stream disconnected - retrying sampling request ({retries}/{max_retries} in {delay:?})...",
            );
        }
        ResponsesStreamRequest::RemoteCompactionV2 => {
            warn!(
                turn_id = %turn_context.sub_id,
                retries,
                max_retries,
                compact_error = %err,
                "remote compaction v2 stream failed; retrying request after delay"
            );
        }
    }
}

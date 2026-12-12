use super::LocalThreadStore;
use crate::CreateThreadParams;
use crate::ThreadStoreError;
use crate::ThreadStoreResult;
use xkodr_rollout::RolloutConfig;
use xkodr_rollout::RolloutRecorder;
use xkodr_rollout::RolloutRecorderParams;

pub(super) async fn create_thread(
    store: &LocalThreadStore,
    params: CreateThreadParams,
) -> ThreadStoreResult<RolloutRecorder> {
    let writer_lock = store.acquire_writer_lock(params.thread_id)?;
    let cwd = params
        .metadata
        .cwd
        .clone()
        .ok_or_else(|| ThreadStoreError::InvalidRequest {
            message: "local thread store requires a cwd".to_string(),
        })?;
    let config = RolloutConfig {
        xkodr_home: store.config.xkodr_home.clone(),
        sqlite_home: store.config.sqlite_home.clone(),
        cwd,
        model_provider_id: params.metadata.model_provider.clone(),
    };
    let base_instructions = params.base_instructions.clone();
    let mut recorder_params = RolloutRecorderParams::new(
        params.thread_id,
        params.forked_from_id,
        params.parent_thread_id,
        params.source,
        params.thread_source,
        params.originator,
        base_instructions.clone().unwrap_or_default(),
        params.dynamic_tools,
    )
    .with_session_id(params.session_id)
    .with_selected_capability_roots(params.selected_capability_roots)
    .with_multi_agent_version(params.multi_agent_version)
    .with_history_mode(params.history_mode)
    .with_subagent_history_start_ordinal(params.subagent_history_start_ordinal)
    .with_initial_window_id(params.initial_window_id);
    if base_instructions.is_none() {
        recorder_params = recorder_params.with_deferred_base_instructions();
    }
    RolloutRecorder::new_with_writer_lock(&config, recorder_params, writer_lock)
        .await
        .map_err(|err| ThreadStoreError::Internal {
            message: format!("failed to initialize local thread recorder: {err}"),
        })
}

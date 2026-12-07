pub const TOOL_CALL_COUNT_METRIC: &str = "xkodr.tool.call";
pub const TOOL_CALL_DURATION_METRIC: &str = "xkodr.tool.call.duration_ms";
pub const TOOL_CALL_UNIFIED_EXEC_METRIC: &str = "xkodr.tool.unified_exec";
pub const TOOL_OUTPUT_REDUCTION_TOKENS_IN_METRIC: &str = "xkodr.tool_output.reduction.tokens_in";
pub const TOOL_OUTPUT_REDUCTION_TOKENS_OUT_METRIC: &str = "xkodr.tool_output.reduction.tokens_out";
pub const TOOL_OUTPUT_REDUCTION_DURATION_US_METRIC: &str =
    "xkodr.tool_output.reduction.duration_us";
pub const TOOL_OUTPUT_RETRIEVAL_METRIC: &str = "xkodr.tool_output.reduction.retrieval";
pub const PROCESS_START_METRIC: &str = "xkodr.process.start";
pub const API_CALL_COUNT_METRIC: &str = "xkodr.api_request";
pub const API_CALL_DURATION_METRIC: &str = "xkodr.api_request.duration_ms";
pub const SSE_EVENT_COUNT_METRIC: &str = "xkodr.sse_event";
pub const SSE_EVENT_DURATION_METRIC: &str = "xkodr.sse_event.duration_ms";
pub const WEBSOCKET_REQUEST_COUNT_METRIC: &str = "xkodr.websocket.request";
pub const WEBSOCKET_REQUEST_DURATION_METRIC: &str = "xkodr.websocket.request.duration_ms";
pub const WEBSOCKET_EVENT_COUNT_METRIC: &str = "xkodr.websocket.event";
pub const WEBSOCKET_EVENT_DURATION_METRIC: &str = "xkodr.websocket.event.duration_ms";
pub const RESPONSES_API_OVERHEAD_DURATION_METRIC: &str = "xkodr.responses_api_overhead.duration_ms";
pub const RESPONSES_API_INFERENCE_TIME_DURATION_METRIC: &str =
    "xkodr.responses_api_inference_time.duration_ms";
pub const RESPONSES_API_ENGINE_IAPI_TTFT_DURATION_METRIC: &str =
    "xkodr.responses_api_engine_iapi_ttft.duration_ms";
pub const RESPONSES_API_ENGINE_SERVICE_TTFT_DURATION_METRIC: &str =
    "xkodr.responses_api_engine_service_ttft.duration_ms";
pub const RESPONSES_API_ENGINE_IAPI_TBT_DURATION_METRIC: &str =
    "xkodr.responses_api_engine_iapi_tbt.duration_ms";
pub const RESPONSES_API_ENGINE_SERVICE_TBT_DURATION_METRIC: &str =
    "xkodr.responses_api_engine_service_tbt.duration_ms";
pub const TURN_E2E_DURATION_METRIC: &str = "xkodr.turn.e2e_duration_ms";
pub const TURN_TTFT_DURATION_METRIC: &str = "xkodr.turn.ttft.duration_ms";
pub const TURN_TTFM_DURATION_METRIC: &str = "xkodr.turn.ttfm.duration_ms";
pub const TURN_NETWORK_PROXY_METRIC: &str = "xkodr.turn.network_proxy";
pub const TURN_TOOL_CALL_METRIC: &str = "xkodr.turn.tool.call";
pub const TURN_TOKEN_USAGE_METRIC: &str = "xkodr.turn.token_usage";
pub const GOAL_CREATED_METRIC: &str = "xkodr.goal.created";
pub const GOAL_RESUMED_METRIC: &str = "xkodr.goal.resumed";
pub const GOAL_COMPLETED_METRIC: &str = "xkodr.goal.completed";
pub const GOAL_BUDGET_LIMITED_METRIC: &str = "xkodr.goal.budget_limited";
pub const GOAL_USAGE_LIMITED_METRIC: &str = "xkodr.goal.usage_limited";
pub const GOAL_BLOCKED_METRIC: &str = "xkodr.goal.blocked";
pub const GOAL_TOKEN_COUNT_METRIC: &str = "xkodr.goal.token_count";
pub const GOAL_DURATION_SECONDS_METRIC: &str = "xkodr.goal.duration_s";
pub const CURATED_PLUGINS_STARTUP_SYNC_METRIC: &str = "xkodr.plugins.startup_sync";
pub const CURATED_PLUGINS_STARTUP_SYNC_FINAL_METRIC: &str = "xkodr.plugins.startup_sync.final";
pub const HOOK_RUN_METRIC: &str = "xkodr.hooks.run";
pub const HOOK_RUN_DURATION_METRIC: &str = "xkodr.hooks.run.duration_ms";
/// Duration for coarse startup phases, tagged by low-cardinality phase and status.
pub const STARTUP_PHASE_DURATION_METRIC: &str = "xkodr.startup.phase.duration_ms";
/// Total runtime of a startup prewarm attempt until it completes, tagged by final status.
pub const STARTUP_PREWARM_DURATION_METRIC: &str = "xkodr.startup_prewarm.duration_ms";
/// Age of the startup prewarm attempt when the first real turn resolves it, tagged by outcome.
pub const STARTUP_PREWARM_AGE_AT_FIRST_TURN_METRIC: &str =
    "xkodr.startup_prewarm.age_at_first_turn_ms";
pub const THREAD_STARTED_METRIC: &str = "xkodr.thread.started";
pub const THREAD_SKILLS_ENABLED_TOTAL_METRIC: &str = "xkodr.thread.skills.enabled_total";
pub const THREAD_SKILLS_KEPT_TOTAL_METRIC: &str = "xkodr.thread.skills.kept_total";
pub const THREAD_SKILLS_DESCRIPTION_TRUNCATED_CHARS_METRIC: &str =
    "xkodr.thread.skills.description_truncated_chars";
pub const THREAD_SKILLS_TRUNCATED_METRIC: &str = "xkodr.thread.skills.truncated";

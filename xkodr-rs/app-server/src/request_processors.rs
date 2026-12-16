use crate::bespoke_event_handling::apply_bespoke_event_handling;
use crate::command_exec::CommandExecManager;
use crate::command_exec::StartCommandExecParams;
use crate::config_manager::ConfigManager;
use crate::error_code::INPUT_TOO_LARGE_ERROR_CODE;
use crate::error_code::invalid_params;
use crate::models::supported_models;
use crate::outgoing_message::ConnectionId;
use crate::outgoing_message::ConnectionRequestId;
use crate::outgoing_message::OutgoingMessageSender;
use crate::outgoing_message::RequestContext;
use crate::outgoing_message::ThreadScopedOutgoingMessageSender;
use crate::skills_watcher::SkillsWatcher;
use crate::thread_status::ThreadWatchManager;
use crate::thread_status::resolve_thread_status;
use chrono::Duration as ChronoDuration;
use chrono::SecondsFormat;
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::collections::HashSet;
use std::io::Error as IoError;
use std::path::Path;
use std::path::PathBuf;
use std::result::Result;
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;
use tokio::sync::Mutex;
use tokio::sync::Semaphore;
use tokio::sync::SemaphorePermit;
use tokio::sync::broadcast;
use tokio::sync::oneshot;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use toml::Value as TomlValue;
use tracing::Instrument;
use tracing::error;
use tracing::info;
use tracing::warn;
use uuid::Uuid;
use xkodr_app_server_protocol::Account;
use xkodr_app_server_protocol::AccountLoginCompletedNotification;
use xkodr_app_server_protocol::AccountUpdatedNotification;
use xkodr_app_server_protocol::AdditionalContextEntry;
use xkodr_app_server_protocol::AdditionalContextKind;
use xkodr_app_server_protocol::AskForApproval;
use xkodr_app_server_protocol::AuthMode;
use xkodr_app_server_protocol::CancelLoginAccountParams;
use xkodr_app_server_protocol::CancelLoginAccountResponse;
use xkodr_app_server_protocol::CancelLoginAccountStatus;
use xkodr_app_server_protocol::ClientInfo;
use xkodr_app_server_protocol::ClientResponsePayload;
use xkodr_app_server_protocol::CollaborationModeListParams;
use xkodr_app_server_protocol::CollaborationModeListResponse;
use xkodr_app_server_protocol::CommandExecParams;
use xkodr_app_server_protocol::CommandExecResizeParams;
use xkodr_app_server_protocol::CommandExecTerminateParams;
use xkodr_app_server_protocol::CommandExecWriteParams;
use xkodr_app_server_protocol::ConfigWarningNotification;
use xkodr_app_server_protocol::ConversationGitInfo;
use xkodr_app_server_protocol::ConversationSummary;
use xkodr_app_server_protocol::DeprecationNoticeNotification;
use xkodr_app_server_protocol::DynamicToolFunctionSpec;
use xkodr_app_server_protocol::DynamicToolNamespaceTool;
use xkodr_app_server_protocol::DynamicToolSpec;
use xkodr_app_server_protocol::EnvironmentAddParams;
use xkodr_app_server_protocol::EnvironmentAddResponse;
use xkodr_app_server_protocol::EnvironmentInfoParams;
use xkodr_app_server_protocol::EnvironmentInfoResponse;
use xkodr_app_server_protocol::EnvironmentShellInfo;
use xkodr_app_server_protocol::EnvironmentStatusKind;
use xkodr_app_server_protocol::EnvironmentStatusParams;
use xkodr_app_server_protocol::EnvironmentStatusResponse;
use xkodr_app_server_protocol::ExperimentalFeature as ApiExperimentalFeature;
use xkodr_app_server_protocol::ExperimentalFeatureListParams;
use xkodr_app_server_protocol::ExperimentalFeatureListResponse;
use xkodr_app_server_protocol::ExperimentalFeatureStage as ApiExperimentalFeatureStage;
use xkodr_app_server_protocol::GetAccountParams;
use xkodr_app_server_protocol::GetAccountResponse;
use xkodr_app_server_protocol::GetAuthStatusParams;
use xkodr_app_server_protocol::GetAuthStatusResponse;
use xkodr_app_server_protocol::GetConversationSummaryParams;
use xkodr_app_server_protocol::GetConversationSummaryResponse;
use xkodr_app_server_protocol::GitDiffToRemoteParams;
use xkodr_app_server_protocol::GitDiffToRemoteResponse;
use xkodr_app_server_protocol::GitInfo as ApiGitInfo;
use xkodr_app_server_protocol::HookMetadata;
use xkodr_app_server_protocol::HooksListParams;
use xkodr_app_server_protocol::HooksListResponse;
use xkodr_app_server_protocol::InitializeParams;
use xkodr_app_server_protocol::InitializeResponse;
use xkodr_app_server_protocol::JSONRPCErrorError;
use xkodr_app_server_protocol::ListMcpServerStatusParams;
use xkodr_app_server_protocol::ListMcpServerStatusResponse;
use xkodr_app_server_protocol::LoginAccountParams;
use xkodr_app_server_protocol::LoginAccountResponse;
use xkodr_app_server_protocol::LoginApiKeyParams;
use xkodr_app_server_protocol::LoginAppBrand;
use xkodr_app_server_protocol::LogoutAccountResponse;
use xkodr_app_server_protocol::MarketplaceAddParams;
use xkodr_app_server_protocol::MarketplaceAddResponse;
use xkodr_app_server_protocol::MarketplaceInterface;
use xkodr_app_server_protocol::MarketplaceRemoveParams;
use xkodr_app_server_protocol::MarketplaceRemoveResponse;
use xkodr_app_server_protocol::MarketplaceUpgradeErrorInfo;
use xkodr_app_server_protocol::MarketplaceUpgradeParams;
use xkodr_app_server_protocol::MarketplaceUpgradeResponse;
use xkodr_app_server_protocol::McpResourceReadParams;
use xkodr_app_server_protocol::McpResourceReadResponse;
use xkodr_app_server_protocol::McpServerOauthLoginCompletedNotification;
use xkodr_app_server_protocol::McpServerOauthLoginParams;
use xkodr_app_server_protocol::McpServerOauthLoginResponse;
use xkodr_app_server_protocol::McpServerRefreshResponse;
use xkodr_app_server_protocol::McpServerStatus;
use xkodr_app_server_protocol::McpServerStatusDetail;
use xkodr_app_server_protocol::McpServerToolCallParams;
use xkodr_app_server_protocol::McpServerToolCallResponse;
use xkodr_app_server_protocol::MockExperimentalMethodParams;
use xkodr_app_server_protocol::MockExperimentalMethodResponse;
use xkodr_app_server_protocol::ModelListParams;
use xkodr_app_server_protocol::ModelListResponse;
use xkodr_app_server_protocol::PermissionProfileListParams;
use xkodr_app_server_protocol::PermissionProfileListResponse;
use xkodr_app_server_protocol::PermissionProfileSummary;
use xkodr_app_server_protocol::PluginDetail;
use xkodr_app_server_protocol::PluginInstallParams;
use xkodr_app_server_protocol::PluginInstallResponse;
use xkodr_app_server_protocol::PluginInstalledParams;
use xkodr_app_server_protocol::PluginInstalledResponse;
use xkodr_app_server_protocol::PluginInterface;
use xkodr_app_server_protocol::PluginListParams;
use xkodr_app_server_protocol::PluginListResponse;
use xkodr_app_server_protocol::PluginMarketplaceEntry;
use xkodr_app_server_protocol::PluginReadParams;
use xkodr_app_server_protocol::PluginReadResponse;
use xkodr_app_server_protocol::PluginSource;
use xkodr_app_server_protocol::PluginSummary;
use xkodr_app_server_protocol::PluginUninstallParams;
use xkodr_app_server_protocol::PluginUninstallResponse;
use xkodr_app_server_protocol::RequestId;
use xkodr_app_server_protocol::ReviewDelivery as ApiReviewDelivery;
use xkodr_app_server_protocol::ReviewStartParams;
use xkodr_app_server_protocol::ReviewStartResponse;
use xkodr_app_server_protocol::ReviewTarget as ApiReviewTarget;
use xkodr_app_server_protocol::SandboxMode;
use xkodr_app_server_protocol::ServerNotification;
use xkodr_app_server_protocol::ServerRequestResolvedNotification;
use xkodr_app_server_protocol::SkillSummary;
use xkodr_app_server_protocol::SkillsConfigWriteParams;
use xkodr_app_server_protocol::SkillsConfigWriteResponse;
use xkodr_app_server_protocol::SkillsExtraRootsSetParams;
use xkodr_app_server_protocol::SkillsExtraRootsSetResponse;
use xkodr_app_server_protocol::SkillsListParams;
use xkodr_app_server_protocol::SkillsListResponse;
use xkodr_app_server_protocol::SortDirection;
use xkodr_app_server_protocol::Thread;
use xkodr_app_server_protocol::ThreadActiveListParams;
use xkodr_app_server_protocol::ThreadActiveListResponse;
use xkodr_app_server_protocol::ThreadArchiveParams;
use xkodr_app_server_protocol::ThreadArchiveResponse;
use xkodr_app_server_protocol::ThreadArchivedNotification;
use xkodr_app_server_protocol::ThreadBackgroundTerminal;
use xkodr_app_server_protocol::ThreadBackgroundTerminalsCleanParams;
use xkodr_app_server_protocol::ThreadBackgroundTerminalsCleanResponse;
use xkodr_app_server_protocol::ThreadBackgroundTerminalsListParams;
use xkodr_app_server_protocol::ThreadBackgroundTerminalsListResponse;
use xkodr_app_server_protocol::ThreadBackgroundTerminalsTerminateParams;
use xkodr_app_server_protocol::ThreadBackgroundTerminalsTerminateResponse;
use xkodr_app_server_protocol::ThreadClosedNotification;
use xkodr_app_server_protocol::ThreadCompactStartParams;
use xkodr_app_server_protocol::ThreadCompactStartResponse;
use xkodr_app_server_protocol::ThreadDecrementElicitationParams;
use xkodr_app_server_protocol::ThreadDecrementElicitationResponse;
use xkodr_app_server_protocol::ThreadDeleteParams;
use xkodr_app_server_protocol::ThreadDeleteResponse;
use xkodr_app_server_protocol::ThreadDeletedNotification;
use xkodr_app_server_protocol::ThreadForkParams;
use xkodr_app_server_protocol::ThreadForkResponse;
use xkodr_app_server_protocol::ThreadGoal;
use xkodr_app_server_protocol::ThreadGoalClearParams;
use xkodr_app_server_protocol::ThreadGoalClearResponse;
use xkodr_app_server_protocol::ThreadGoalClearedNotification;
use xkodr_app_server_protocol::ThreadGoalGetParams;
use xkodr_app_server_protocol::ThreadGoalGetResponse;
use xkodr_app_server_protocol::ThreadGoalResetParams;
use xkodr_app_server_protocol::ThreadGoalResetResponse;
use xkodr_app_server_protocol::ThreadGoalResumeParams;
use xkodr_app_server_protocol::ThreadGoalResumeTurnDisposition;
use xkodr_app_server_protocol::ThreadGoalSetParams;
use xkodr_app_server_protocol::ThreadGoalSetResponse;
use xkodr_app_server_protocol::ThreadGoalStatus;
use xkodr_app_server_protocol::ThreadGoalUpdatedNotification;
use xkodr_app_server_protocol::ThreadHistoryBuilder;
use xkodr_app_server_protocol::ThreadIncrementElicitationParams;
use xkodr_app_server_protocol::ThreadIncrementElicitationResponse;
use xkodr_app_server_protocol::ThreadInjectItemsParams;
use xkodr_app_server_protocol::ThreadInjectItemsResponse;
use xkodr_app_server_protocol::ThreadItem;
use xkodr_app_server_protocol::ThreadItemEntry;
use xkodr_app_server_protocol::ThreadItemsListParams;
use xkodr_app_server_protocol::ThreadItemsListResponse;
use xkodr_app_server_protocol::ThreadListCwdFilter;
use xkodr_app_server_protocol::ThreadListParams;
use xkodr_app_server_protocol::ThreadListResponse;
use xkodr_app_server_protocol::ThreadLoadedListParams;
use xkodr_app_server_protocol::ThreadLoadedListResponse;
use xkodr_app_server_protocol::ThreadMcpServerAttachState;
use xkodr_app_server_protocol::ThreadMcpServerAttachment;
use xkodr_app_server_protocol::ThreadMcpServersAttachParams;
use xkodr_app_server_protocol::ThreadMcpServersAttachResponse;
use xkodr_app_server_protocol::ThreadMetadataGitInfoUpdateParams;
use xkodr_app_server_protocol::ThreadMetadataUpdateParams;
use xkodr_app_server_protocol::ThreadMetadataUpdateResponse;
use xkodr_app_server_protocol::ThreadNameUpdateSource;
use xkodr_app_server_protocol::ThreadNameUpdatedNotification;
use xkodr_app_server_protocol::ThreadReadParams;
use xkodr_app_server_protocol::ThreadReadResponse;
use xkodr_app_server_protocol::ThreadResumeInitialTurnsPageParams;
use xkodr_app_server_protocol::ThreadResumeParams;
use xkodr_app_server_protocol::ThreadResumeResponse;
use xkodr_app_server_protocol::ThreadRollbackParams;
use xkodr_app_server_protocol::ThreadSearchOccurrence;
use xkodr_app_server_protocol::ThreadSearchOccurrencesParams;
use xkodr_app_server_protocol::ThreadSearchOccurrencesResponse;
use xkodr_app_server_protocol::ThreadSearchParams;
use xkodr_app_server_protocol::ThreadSearchResponse;
use xkodr_app_server_protocol::ThreadSearchResult;
use xkodr_app_server_protocol::ThreadSearchTextRange;
use xkodr_app_server_protocol::ThreadSetNameParams;
use xkodr_app_server_protocol::ThreadSetNameResponse;
use xkodr_app_server_protocol::ThreadSettings;
use xkodr_app_server_protocol::ThreadSettingsUpdateParams;
use xkodr_app_server_protocol::ThreadSettingsUpdateResponse;
use xkodr_app_server_protocol::ThreadShellCommandParams;
use xkodr_app_server_protocol::ThreadShellCommandResponse;
use xkodr_app_server_protocol::ThreadSortKey;
use xkodr_app_server_protocol::ThreadSourceKind;
use xkodr_app_server_protocol::ThreadStartParams;
use xkodr_app_server_protocol::ThreadStartResponse;
use xkodr_app_server_protocol::ThreadStartedNotification;
use xkodr_app_server_protocol::ThreadStatus;
use xkodr_app_server_protocol::ThreadTurnsListParams;
use xkodr_app_server_protocol::ThreadTurnsListResponse;
use xkodr_app_server_protocol::ThreadUnarchiveParams;
use xkodr_app_server_protocol::ThreadUnarchiveResponse;
use xkodr_app_server_protocol::ThreadUnarchivedNotification;
use xkodr_app_server_protocol::ThreadUnsubscribeParams;
use xkodr_app_server_protocol::ThreadUnsubscribeResponse;
use xkodr_app_server_protocol::ThreadUnsubscribeStatus;
use xkodr_app_server_protocol::Turn;
use xkodr_app_server_protocol::TurnEnvironmentParams;
use xkodr_app_server_protocol::TurnError;
use xkodr_app_server_protocol::TurnInterruptParams;
use xkodr_app_server_protocol::TurnInterruptResponse;
use xkodr_app_server_protocol::TurnItemsView;
use xkodr_app_server_protocol::TurnStartParams;
use xkodr_app_server_protocol::TurnStartResponse;
use xkodr_app_server_protocol::TurnStatus;
use xkodr_app_server_protocol::TurnSteerCancelParams;
use xkodr_app_server_protocol::TurnSteerCancelResponse;
use xkodr_app_server_protocol::TurnSteerCancelStatus;
use xkodr_app_server_protocol::TurnSteerParams;
use xkodr_app_server_protocol::TurnSteerResponse;
use xkodr_app_server_protocol::UserInput as V2UserInput;
use xkodr_app_server_protocol::XkodrErrorInfo;
use xkodr_arg0::Arg0DispatchPaths;
use xkodr_config::CloudConfigBundleLoadError;
use xkodr_config::CloudConfigBundleLoadErrorCode;
use xkodr_config::ConfigLayerStack;
use xkodr_config::loader::project_trust_key;
use xkodr_config::types::McpServerTransportConfig;
use xkodr_core::ForkSnapshot;
use xkodr_core::NewThread;
use xkodr_core::StartThreadOptions;
use xkodr_core::SteerInputError;
use xkodr_core::ThreadConfigSnapshot;
use xkodr_core::ThreadManager;
use xkodr_core::XkodrThread;
use xkodr_core::XkodrThreadSettingsOverrides;
use xkodr_core::config::Config;
use xkodr_core::config::ConfigOverrides;
use xkodr_core::config::edit::ConfigEdit;
use xkodr_core::config::edit::ConfigEditsBuilder;
use xkodr_core::exec::ExecCapturePolicy;
use xkodr_core::exec::ExecExpiration;
use xkodr_core::exec::ExecParams;
use xkodr_core::exec_env::create_env;
use xkodr_core::path_utils;
use xkodr_core::sandboxing::SandboxPermissions;
use xkodr_core::truncate_rollout_after_turn_id;
use xkodr_core::truncate_rollout_before_turn_id;
use xkodr_core_plugins::PluginInstallError as CorePluginInstallError;
use xkodr_core_plugins::PluginInstallRequest;
use xkodr_core_plugins::PluginReadRequest;
use xkodr_core_plugins::PluginUninstallError as CorePluginUninstallError;
use xkodr_core_plugins::loader::load_plugin_mcp_servers;
use xkodr_core_plugins::manifest::PluginManifestInterface;
use xkodr_core_plugins::marketplace::MarketplaceError;
use xkodr_core_plugins::marketplace::MarketplacePluginSource;
use xkodr_core_plugins::marketplace_add::MarketplaceAddError;
use xkodr_core_plugins::marketplace_add::MarketplaceAddRequest;
use xkodr_core_plugins::marketplace_add::add_marketplace as add_marketplace_to_xkodr_home;
use xkodr_core_plugins::marketplace_remove::MarketplaceRemoveError;
use xkodr_core_plugins::marketplace_remove::MarketplaceRemoveRequest as CoreMarketplaceRemoveRequest;
use xkodr_core_plugins::marketplace_remove::remove_marketplace;
use xkodr_exec_server::EnvironmentManager;
use xkodr_exec_server::EnvironmentObservedStatus;
use xkodr_exec_server::LOCAL_ENVIRONMENT_ID;
use xkodr_exec_server::LOCAL_FS;
use xkodr_features::FEATURES;
use xkodr_features::Feature;
use xkodr_features::Stage;
use xkodr_git_utils::git_diff_to_remote;
use xkodr_git_utils::resolve_root_git_project_for_trust;
use xkodr_login::AuthManager;
use xkodr_login::LoginSuccessPage;
use xkodr_login::LoginSuccessPageBrand;
use xkodr_login::ServerOptions as LoginServerOptions;
use xkodr_login::ShutdownHandle;
use xkodr_login::XKODR_OPEN_APP_URL;
use xkodr_login::XkodrAuth;
use xkodr_login::complete_device_code_login;
use xkodr_login::login_with_api_key;
use xkodr_login::login_with_bedrock_api_key;
use xkodr_login::oauth_client_id;
use xkodr_login::request_device_code;
use xkodr_login::run_login_server;
use xkodr_mcp::McpRuntimeContext;
use xkodr_mcp::McpServerStatusSnapshot;
use xkodr_mcp::McpSnapshotDetail;
use xkodr_mcp::collect_mcp_server_status_snapshot_with_detail;
use xkodr_mcp::discover_supported_scopes_with_http_client;
use xkodr_mcp::read_mcp_resource as read_mcp_resource_without_thread;
use xkodr_mcp::resolve_oauth_scopes;
use xkodr_model_provider::create_model_provider;
use xkodr_models_manager::collaboration_mode_presets::builtin_collaboration_mode_presets;
use xkodr_protocol::ThreadId;
use xkodr_protocol::config_types::CollaborationMode;
use xkodr_protocol::config_types::ForcedLoginMethod;
use xkodr_protocol::config_types::ReasoningSummary;
use xkodr_protocol::config_types::TrustLevel;
use xkodr_protocol::error::Result as XkodrResult;
use xkodr_protocol::error::XkodrErr;
use xkodr_protocol::models::ResponseItem;
use xkodr_protocol::openai_models::ReasoningEffort;
use xkodr_protocol::protocol::AgentStatus;
use xkodr_protocol::protocol::EventMsg;
use xkodr_protocol::protocol::InitialHistory;
use xkodr_protocol::protocol::McpAuthStatus as CoreMcpAuthStatus;
use xkodr_protocol::protocol::Op;
use xkodr_protocol::protocol::ResumedHistory;
use xkodr_protocol::protocol::ReviewDelivery as CoreReviewDelivery;
use xkodr_protocol::protocol::ReviewRequest;
use xkodr_protocol::protocol::ReviewTarget as CoreReviewTarget;
use xkodr_protocol::protocol::RolloutItem;
use xkodr_protocol::protocol::SessionConfiguredEvent;
use xkodr_protocol::protocol::TurnEnvironmentSelection;
use xkodr_protocol::protocol::TurnEnvironmentSelections;
use xkodr_protocol::protocol::W3cTraceContext;
use xkodr_protocol::protocol::strip_user_message_prefix;
use xkodr_protocol::user_input::MAX_USER_INPUT_TEXT_CHARS;
use xkodr_protocol::user_input::UserInput as CoreInputItem;
use xkodr_rmcp_client::perform_oauth_login_return_url_with_http_client;
use xkodr_rollout::is_persisted_rollout_item;
use xkodr_rollout::state_db::StateDbHandle;
use xkodr_rollout::state_db::reconcile_rollout;
use xkodr_state::ThreadMetadata;
use xkodr_state::log_db::LogDbLayer;
use xkodr_thread_store::ArchiveThreadParams as StoreArchiveThreadParams;
use xkodr_thread_store::DeleteThreadParams as StoreDeleteThreadParams;
use xkodr_thread_store::GitInfoPatch as StoreGitInfoPatch;
use xkodr_thread_store::ListItemsParams as StoreListItemsParams;
use xkodr_thread_store::ListThreadsParams as StoreListThreadsParams;
use xkodr_thread_store::ListTurnsParams as StoreListTurnsParams;
use xkodr_thread_store::LoadThreadHistoryParams as StoreLoadThreadHistoryParams;
use xkodr_thread_store::LocalThreadStore;
use xkodr_thread_store::ReadThreadByRolloutPathParams as StoreReadThreadByRolloutPathParams;
use xkodr_thread_store::ReadThreadParams as StoreReadThreadParams;
use xkodr_thread_store::SearchThreadOccurrencesParams as StoreSearchThreadOccurrencesParams;
use xkodr_thread_store::SearchThreadsParams as StoreSearchThreadsParams;
use xkodr_thread_store::SortDirection as StoreSortDirection;
use xkodr_thread_store::StoredThread;
use xkodr_thread_store::StoredTurn;
use xkodr_thread_store::StoredTurnItemsView;
use xkodr_thread_store::StoredTurnStatus;
use xkodr_thread_store::ThreadMetadataPatch as StoreThreadMetadataPatch;
use xkodr_thread_store::ThreadRelationFilter as StoreThreadRelationFilter;
use xkodr_thread_store::ThreadSortKey as StoreThreadSortKey;
use xkodr_thread_store::ThreadStore;
use xkodr_thread_store::ThreadStoreError;
use xkodr_utils_absolute_path::AbsolutePathBuf;
use xkodr_utils_pty::DEFAULT_OUTPUT_BYTES_CAP;

const DEEPGRAM_PROVIDER_ID_PREFIX: &str = "xkodr_deepgram_voice";
const DEEPGRAM_CREDENTIAL_DISPLAY_NAME: &str = "Deepgram Speech API";

fn deepgram_credential_provider_id(
    config: &Config,
    provider_ids: impl IntoIterator<Item = String>,
) -> String {
    let mut existing_provider_ids: HashSet<String> =
        config.model_providers.keys().cloned().collect();
    existing_provider_ids.insert(config.model_provider_id.clone());
    existing_provider_ids.extend(provider_ids);

    let mut candidate = DEEPGRAM_PROVIDER_ID_PREFIX.to_string();
    let mut suffix = 1;
    while existing_provider_ids.contains(&candidate) {
        candidate = format!("{DEEPGRAM_PROVIDER_ID_PREFIX}_{suffix}");
        suffix += 1;
    }
    candidate
}

mod account_processor;
mod bedrock_auth;
mod catalog_processor;
mod command_exec_processor;
mod config_processor;
mod environment_processor;
mod fs_processor;
mod git_processor;
mod initialize_processor;
mod marketplace_processor;
mod mcp_processor;
mod model_manager_processor;
mod model_router_report_processor;
mod plugins;
mod process_exec_processor;
mod remote_session_activity;
mod search;
mod session_script_processor;
mod thread_fork_goal;
mod thread_processor;
mod token_usage_replay;
mod turn_processor;
mod voice_catalog;
mod voice_processor;

pub(crate) use account_processor::AccountRequestProcessor;
pub(crate) use catalog_processor::CatalogRequestProcessor;
pub(crate) use command_exec_processor::CommandExecRequestProcessor;
pub(crate) use config_processor::ConfigRequestProcessor;
pub(crate) use environment_processor::EnvironmentRequestProcessor;
pub(crate) use fs_processor::FsRequestProcessor;
pub(crate) use git_processor::GitRequestProcessor;
pub(crate) use initialize_processor::InitializeRequestProcessor;
pub(crate) use marketplace_processor::MarketplaceRequestProcessor;
pub(crate) use mcp_processor::McpRequestProcessor;
pub(crate) use model_manager_processor::ModelManagerRequestProcessor;
pub(crate) use model_router_report_processor::ModelRouterReportRequestProcessor;
pub(crate) use plugins::PluginRequestProcessor;
pub(crate) use process_exec_processor::ProcessExecRequestProcessor;
pub(crate) use search::SearchRequestProcessor;
pub(crate) use thread_goal_processor::ThreadGoalRequestProcessor;
pub(crate) use thread_processor::ThreadRequestProcessor;
pub(crate) use turn_processor::TurnRequestProcessor;
pub(crate) use voice_processor::VoiceRequestProcessor;

use crate::error_code::internal_error;
use crate::error_code::invalid_request;
use crate::filters::compute_source_filters;
use crate::filters::source_kind_matches;
use crate::thread_state::ThreadListenerCommand;
use crate::thread_state::ThreadState;
use crate::thread_state::ThreadStateManager;
use token_usage_replay::restored_token_usage_turn_id;
use token_usage_replay::send_thread_token_usage_update_to_connection;

fn resolve_request_cwd(cwd: Option<PathBuf>) -> Result<Option<AbsolutePathBuf>, JSONRPCErrorError> {
    cwd.map(|cwd| {
        AbsolutePathBuf::relative_to_current_dir(path_utils::normalize_for_native_workdir(cwd))
            .map_err(|err| invalid_request(format!("invalid cwd: {err}")))
    })
    .transpose()
}

fn resolve_turn_environment_selections(
    thread_manager: &ThreadManager,
    environments: Option<Vec<TurnEnvironmentParams>>,
) -> Result<Option<Vec<TurnEnvironmentSelection>>, JSONRPCErrorError> {
    let Some(environments) = environments else {
        return Ok(None);
    };
    let mut selections = Vec::with_capacity(environments.len());
    for environment in environments {
        let environment_id = environment.environment_id;
        let cwd = environment
            .cwd
            .to_inferred_path_uri()
            .ok_or_else(|| {
                invalid_request(format!(
                    "invalid cwd for environment `{environment_id}`: path `{}` does not use absolute POSIX or Windows path syntax",
                    environment.cwd
                ))
            })?;
        let workspace_roots = environment
            .runtime_workspace_roots
            .map(|roots| {
                let mut resolved_roots = Vec::new();
                for root in roots {
                    let root = root.to_inferred_path_uri().ok_or_else(|| {
                        invalid_request(format!(
                            "invalid runtime workspace root for environment `{environment_id}`: path `{root}` does not use absolute POSIX or Windows path syntax"
                        ))
                    })?;
                    if !resolved_roots.contains(&root) {
                        resolved_roots.push(root);
                    }
                }
                Ok::<_, JSONRPCErrorError>(resolved_roots)
            })
            .transpose()?
            .unwrap_or_else(|| vec![cwd.clone()]);
        selections.push(TurnEnvironmentSelection {
            environment_id,
            cwd,
            workspace_roots,
        });
    }
    thread_manager
        .validate_environment_selections(&selections)
        .map_err(environment_selection_error)?;
    Ok(Some(selections))
}

fn resolve_runtime_workspace_roots(workspace_roots: Vec<AbsolutePathBuf>) -> Vec<AbsolutePathBuf> {
    let mut resolved_roots = Vec::new();
    for root in workspace_roots {
        if !resolved_roots.iter().any(|existing| existing == &root) {
            resolved_roots.push(root);
        }
    }
    resolved_roots
}

mod config_errors;
mod request_errors;
mod thread_delete;
mod thread_goal_processor;
mod thread_lifecycle;
mod thread_resume_redaction;
mod thread_summary;

use self::config_errors::*;
use self::request_errors::*;
use self::thread_goal_processor::api_thread_goal_from_state;
use self::thread_lifecycle::*;
use self::thread_resume_redaction::*;
use self::thread_summary::*;

pub(crate) use self::thread_lifecycle::populate_thread_turns_from_history;
pub(crate) use self::thread_processor::thread_from_stored_thread;
pub(crate) use self::thread_summary::thread_settings_from_config_snapshot;
pub(crate) use self::thread_summary::thread_settings_from_core_snapshot;

pub(crate) fn build_legacy_api_turns_from_rollout_items(items: &[RolloutItem]) -> Vec<Turn> {
    let mut builder = ThreadHistoryBuilder::new();
    let mut previous_changes: Option<Vec<xkodr_app_server_protocol::ThreadHistoryItemChange>> =
        None;
    let mut item_activity: std::collections::HashMap<(String, String), i64> =
        std::collections::HashMap::new();
    for item in items {
        if let RolloutItem::EventMsg(EventMsg::HistoryItemTimestamp { activity_at_ms }) = item {
            if let Some(changes) = previous_changes.take() {
                for change in changes {
                    item_activity
                        .entry((change.turn_id, change.item.id().to_string()))
                        .or_insert(activity_at_ms.div_euclid(1000));
                }
            }
            continue;
        }
        previous_changes = None;
        if is_persisted_rollout_item(item, xkodr_protocol::protocol::ThreadHistoryMode::Legacy) {
            let changes = builder.handle_rollout_item_with_changes(item);
            if let RolloutItem::EventMsg(EventMsg::ItemCompleted(event)) = item
                && let Some(activity_at_ms) = event.started_at_ms
                && activity_at_ms > 0
            {
                for change in &changes.changed_items {
                    item_activity
                        .entry((change.turn_id.clone(), change.item.id().to_string()))
                        .or_insert(activity_at_ms.div_euclid(1000));
                }
            }
            previous_changes = Some(changes.changed_items);
        }
    }
    let mut turns = builder.finish();
    for turn in &mut turns {
        for item in &turn.items {
            if let Some(activity_at) = item_activity.get(&(turn.id.clone(), item.id().to_string()))
            {
                turn.item_activity_at
                    .insert(item.id().to_string(), *activity_at);
            }
        }
    }
    turns
}

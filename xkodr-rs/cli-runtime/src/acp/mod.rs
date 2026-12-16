mod config;
mod events;
mod session;

use agent_client_protocol::Agent;
use agent_client_protocol::Stdio;
use agent_client_protocol::v1::schema::AgentCapabilities;
use agent_client_protocol::v1::schema::CancelNotification;
use agent_client_protocol::v1::schema::Implementation;
use agent_client_protocol::v1::schema::InitializeRequest;
use agent_client_protocol::v1::schema::InitializeResponse;
use agent_client_protocol::v1::schema::LoadSessionRequest;
use agent_client_protocol::v1::schema::McpCapabilities;
use agent_client_protocol::v1::schema::NewSessionRequest;
use agent_client_protocol::v1::schema::PromptCapabilities;
use agent_client_protocol::v1::schema::PromptRequest;
use agent_client_protocol::v1::schema::SetSessionConfigOptionRequest;
use anyhow::Context;
use anyhow::Result;
use std::sync::Arc;
use xkodr_app_server_client::DEFAULT_IN_PROCESS_CHANNEL_CAPACITY;
use xkodr_app_server_client::EnvironmentManager;
use xkodr_app_server_client::ExecServerRuntimePaths;
use xkodr_app_server_client::InProcessAppServerClient;
use xkodr_app_server_client::InProcessClientStartArgs;
use xkodr_app_server_protocol::ConfigWarningNotification;
use xkodr_config::CloudConfigBundleLoader;
use xkodr_config::LoaderOverrides;
use xkodr_core::config::ConfigBuilder;
use xkodr_core::config::ConfigOverrides;
use xkodr_core::config::find_xkodr_home;
use xkodr_protocol::config_types::SandboxMode;
use xkodr_protocol::protocol::AskForApproval;
use xkodr_protocol::protocol::SessionSource;
use xkodr_utils_cli::ApprovalModeCliArg;

use crate::AcpCommand;
use xkodr_arg0::Arg0DispatchPaths;

pub(super) async fn run(
    command: AcpCommand,
    arg0_paths: Arg0DispatchPaths,
    loader_overrides: LoaderOverrides,
) -> Result<()> {
    if command.shared.oss || command.shared.oss_provider.is_some() {
        anyhow::bail!("`xkodr acp` does not support `--oss` or `--local-provider` yet");
    }
    if !command.shared.images.is_empty() {
        anyhow::bail!("`xkodr acp` does not support `--image` yet");
    }

    let cli_overrides = command
        .config_overrides
        .parse_overrides()
        .map_err(anyhow::Error::msg)?;
    let xkodr_home = find_xkodr_home().context("failed to find Xkodr home")?;
    let (approval_policy, sandbox_mode) = if command.shared.dangerously_bypass_approvals_and_sandbox
    {
        (
            Some(AskForApproval::Never),
            Some(SandboxMode::DangerFullAccess),
        )
    } else {
        (
            command.approval_policy.map(ApprovalModeCliArg::into),
            command.shared.sandbox_mode.map(Into::into),
        )
    };
    let session_approval_policy = approval_policy.clone().map(Into::into);
    let session_sandbox = sandbox_mode.map(Into::into);
    let config_overrides = ConfigOverrides {
        model_was_explicitly_selected: Some(command.shared.model.is_some()),
        model: command.shared.model,
        approval_policy,
        sandbox_mode,
        cwd: command.shared.cwd,
        xkodr_self_exe: arg0_paths.xkodr_self_exe.clone(),
        xkodr_linux_sandbox_exe: arg0_paths.xkodr_linux_sandbox_exe.clone(),
        main_execve_wrapper_exe: arg0_paths.main_execve_wrapper_exe.clone(),
        bypass_hook_trust: command.shared.bypass_hook_trust.then_some(true),
        additional_writable_roots: command.shared.add_dir,
        ..Default::default()
    };
    let cloud_config_bundle = CloudConfigBundleLoader::default();
    let config = ConfigBuilder::default()
        .xkodr_home(xkodr_home.to_path_buf())
        .cli_overrides(cli_overrides.clone())
        .loader_overrides(loader_overrides.clone())
        .strict_config(command.strict_config)
        .harness_overrides(config_overrides)
        .cloud_config_bundle(cloud_config_bundle.clone())
        .build()
        .await
        .context("failed to load Xkodr configuration")?;
    let local_runtime_paths = ExecServerRuntimePaths::from_optional_paths(
        arg0_paths.xkodr_self_exe.clone(),
        arg0_paths.xkodr_linux_sandbox_exe.clone(),
    )?;
    let state_db = xkodr_core::init_state_db(&config).await;
    let environment_manager =
        EnvironmentManager::from_xkodr_home(config.xkodr_home.clone(), Some(local_runtime_paths))
            .await
            .context("failed to initialize Xkodr execution environment")?;
    let client = InProcessAppServerClient::start(InProcessClientStartArgs {
        arg0_paths,
        config: Arc::new(config.clone()),
        cli_overrides,
        loader_overrides,
        strict_config: command.strict_config,
        cloud_config_bundle,
        log_db: None,
        state_db,
        environment_manager: Arc::new(environment_manager),
        config_warnings: config
            .startup_warnings
            .iter()
            .map(|summary| ConfigWarningNotification {
                summary: summary.clone(),
                details: None,
                path: None,
                range: None,
            })
            .collect(),
        session_source: SessionSource::Cli,
        enable_xkodr_api_key_env: true,
        client_name: "xkodr-acp".to_string(),
        client_version: crate::version::xkodr_cli_version().to_string(),
        experimental_api: true,
        mcp_server_openai_form_elicitation: false,
        opt_out_notification_methods: Vec::new(),
        channel_capacity: DEFAULT_IN_PROCESS_CHANNEL_CAPACITY,
    })
    .await
    .context("failed to start the in-process app server")?;

    let registry = config.model_registry.snapshot();
    let default_model = config
        .model
        .clone()
        .or_else(|| {
            registry
                .providers
                .get(&config.model_provider_id)
                .map(|provider| provider.default_model.clone())
        })
        .filter(|model| !model.is_empty())
        .context("`xkodr acp` requires a configured model or `--model`")?;
    let mut models = registry
        .providers
        .values()
        .flat_map(|provider| provider.models.keys().cloned())
        .collect::<Vec<_>>();
    models.push(default_model.clone());
    models.sort();
    models.dedup();
    let mut providers = config.model_providers.keys().cloned().collect::<Vec<_>>();
    providers.sort();
    let (state, resolutions) = session::AppState::new(
        client.request_handle(),
        default_model,
        config.model_provider_id.clone(),
        config::RouteOptions { models, providers },
        session_approval_policy,
        session_sandbox,
    );
    let state = Arc::new(state);
    let event_client = client;
    let event_state = state.clone();
    let initialize_state = state.clone();
    let identity = serde_json::json!({
        "xkodr/sessionIdentity": {
            "version": 1,
            "sessionIdEqualsNativeThreadId": true,
            "executablePath": std::env::current_exe().ok().map(|path| path.to_string_lossy().into_owned()),
            "processId": std::process::id(),
            "xkodrHome": config.xkodr_home.to_string_lossy(),
            "attested": false,
        }
    })
    .as_object()
    .cloned();
    let new_session_state = state.clone();
    let load_session_state = state.clone();
    let prompt_state = state.clone();
    let cancel_state = state.clone();
    let config_state = state.clone();
    Agent
        .v1()
        .name("xkodr")
        .with_spawned(async move |connection| {
            events::run(event_client, event_state, connection, resolutions).await
        })
        .on_receive_request(
            async move |request: InitializeRequest, responder, _connection| {
                let supports_plan = serde_json::to_value(&request)
                    .ok()
                    .and_then(|value| {
                        value
                            .pointer("/clientCapabilities/plan")
                            .map(|plan| plan.is_object())
                    })
                    .unwrap_or(false);
                initialize_state.set_plan_supported(supports_plan);
                let capabilities = AgentCapabilities::new()
                    .load_session(true)
                    .mcp_capabilities(McpCapabilities::new().http(true))
                    .prompt_capabilities(PromptCapabilities::new())
                    .meta(identity.clone());
                let response = InitializeResponse::new(request.protocol_version)
                    .agent_capabilities(capabilities)
                    .agent_info(Implementation::new(
                        "xkodr",
                        crate::version::xkodr_cli_version(),
                    ));
                responder.respond(response)
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |request: NewSessionRequest, responder, connection| {
                let state = new_session_state.clone();
                connection.spawn(async move {
                    match state.new_session(request).await {
                        Ok(response) => responder.respond(response)?,
                        Err(message) => responder.respond_with_internal_error(message)?,
                    }
                    Ok(())
                })?;
                Ok(())
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |request: LoadSessionRequest, responder, connection| {
                let state = load_session_state.clone();
                let task_connection = connection.clone();
                connection.spawn(async move {
                    match state.load_session(request, &task_connection).await {
                        Ok(response) => responder.respond(response)?,
                        Err(()) => responder
                            .respond_with_internal_error("Xkodr could not load the ACP session")?,
                    }
                    Ok(())
                })?;
                Ok(())
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |request: SetSessionConfigOptionRequest, responder, connection| {
                let state = config_state.clone();
                connection.spawn(async move {
                    match state.set_config_option(request).await {
                        Ok(response) => responder.respond(response)?,
                        Err(message) => responder.respond_with_internal_error(message)?,
                    }
                    Ok(())
                })?;
                Ok(())
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |request: PromptRequest, responder, connection| {
                let state = prompt_state.clone();
                let task_connection = connection.clone();
                connection.spawn(async move {
                    match state.prompt(request, &task_connection).await {
                        Ok(response) => responder.respond(response)?,
                        Err(message) => responder.respond_with_internal_error(message)?,
                    }
                    Ok(())
                })?;
                Ok(())
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_notification(
            async move |notification: CancelNotification, connection| {
                let state = cancel_state.clone();
                let session_id = notification.session_id.to_string();
                connection.spawn(async move {
                    state.cancel(&session_id).await;
                    Ok(())
                })?;
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .connect_to(Stdio::new())
        .await
        .context("ACP stdio connection failed")?;
    Ok(())
}

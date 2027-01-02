use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;

use tokio::sync::Mutex as AsyncMutex;
use xkodr_api::RouteAwareAuthHttpTransport;
use xkodr_app_server_protocol::JSONRPCErrorError;
use xkodr_app_server_protocol::ManagedModelSettings;
use xkodr_app_server_protocol::ManagedProviderAccount;
use xkodr_app_server_protocol::ManagedProviderAccountKind;
use xkodr_app_server_protocol::ManagedProviderSettings;
use xkodr_app_server_protocol::ModelManagerReadResponse;
use xkodr_app_server_protocol::ModelManagerUpdateParams;
use xkodr_app_server_protocol::ModelManagerUpdateResponse;
use xkodr_app_server_protocol::ModelProviderAccountSelectParams;
use xkodr_app_server_protocol::ModelProviderAccountSelectResponse;
use xkodr_app_server_protocol::ModelProviderApiKeyDeleteParams;
use xkodr_app_server_protocol::ModelProviderApiKeyDeleteResponse;
use xkodr_app_server_protocol::ModelProviderApiKeySetParams;
use xkodr_app_server_protocol::ModelProviderApiKeySetResponse;
use xkodr_app_server_protocol::ModelProviderOauthDeleteParams;
use xkodr_app_server_protocol::ModelProviderOauthDeleteResponse;
use xkodr_app_server_protocol::ModelProviderOauthStartParams;
use xkodr_app_server_protocol::ModelProviderOauthStartResponse;
use xkodr_core::ThreadManager;
use xkodr_core::config::Config;
use xkodr_login::AuthManager;
use xkodr_login::OpenAiAccountKind;
use xkodr_login::ProviderCredentialStore;
use xkodr_login::XkodrAuth;
use xkodr_login::login_with_api_key;
use xkodr_model_provider_info::AMAZON_BEDROCK_PROVIDER_ID;
use xkodr_model_provider_info::ANTHROPIC_PROVIDER_ID;
use xkodr_model_provider_info::OPENAI_PROVIDER_ID;
use xkodr_models_manager::instructions::load_prompt_override;
use xkodr_models_manager::instructions::prompt_override_path;
use xkodr_models_manager::instructions::resolve_instructions;
use xkodr_models_manager::manager::SharedModelsManager;
use xkodr_models_manager::model_info::model_info_from_provider_catalog_slug;
use xkodr_models_manager::registry::ManagedModel;
use xkodr_models_manager::registry::ModelRegistry;
use xkodr_models_manager::registry::ProviderModelConfig;
use xkodr_models_manager::registry::SharedModelRegistry;
use xkodr_protocol::ThreadId;
use xkodr_protocol::config_types::ForcedLoginMethod;
use xkodr_protocol::openai_models::ReasoningEffort;
use xkodr_protocol::openai_models::ReasoningEffortPreset;
use xkodr_provider_anthropic::AnthropicOAuthBrowserLogin;
use xkodr_provider_anthropic::AnthropicOAuthBrowserLoginCancellation;
use xkodr_provider_anthropic::AnthropicOAuthCredential;
use xkodr_provider_anthropic::anthropic_oauth_selection_generation;
use xkodr_provider_anthropic::delete_anthropic_oauth_account;
use xkodr_provider_anthropic::list_anthropic_oauth_accounts;
use xkodr_provider_anthropic::load_anthropic_oauth_credentials;
use xkodr_provider_anthropic::select_anthropic_oauth_account;
use xkodr_provider_anthropic::store_anthropic_oauth_credential_named_if_generation;
use xkodr_provider_anthropic::with_anthropic_oauth_api_key_switch;

use crate::error_code::internal_error;
use crate::error_code::invalid_params;

const ANTHROPIC_ACCOUNTS_PATH: [&str; 3] = ["providers", "anthropic", "accounts"];

#[derive(Default)]
struct AnthropicOauthLoginState {
    generation: u64,
    active_auth_url: Option<String>,
    active_cancellation: Option<AnthropicOAuthBrowserLoginCancellation>,
}

#[derive(Clone)]
pub(crate) struct ModelManagerRequestProcessor {
    config: Arc<Config>,
    auth_manager: Arc<AuthManager>,
    registry: SharedModelRegistry,
    models_manager: SharedModelsManager,
    thread_manager: Arc<ThreadManager>,
    credentials: ProviderCredentialStore,
    anthropic_oauth_login_state: Arc<Mutex<AnthropicOauthLoginState>>,
    anthropic_oauth_operation_lock: Arc<AsyncMutex<()>>,
}

impl ModelManagerRequestProcessor {
    pub(crate) fn new(
        config: Arc<Config>,
        auth_manager: Arc<AuthManager>,
        models_manager: SharedModelsManager,
        thread_manager: Arc<ThreadManager>,
    ) -> Self {
        Self {
            registry: config.model_registry.clone(),
            credentials: auth_manager.provider_credentials(),
            anthropic_oauth_login_state: Arc::new(Mutex::new(AnthropicOauthLoginState::default())),
            anthropic_oauth_operation_lock: Arc::new(AsyncMutex::new(())),
            config,
            auth_manager,
            models_manager,
            thread_manager,
        }
    }

    pub(crate) async fn read(
        &self,
        params: xkodr_app_server_protocol::ModelManagerReadParams,
    ) -> Result<ModelManagerReadResponse, JSONRPCErrorError> {
        let session_selections = if let Some(thread_id) = params.thread_id.as_deref() {
            let thread_id =
                ThreadId::from_string(thread_id).map_err(|_| invalid_params("invalid threadId"))?;
            Some(
                self.thread_manager
                    .get_thread(thread_id)
                    .await
                    .map_err(|_| invalid_params("thread not found"))?
                    .provider_account_selections()
                    .await,
            )
        } else {
            None
        };
        let mut registry = self.registry.snapshot();
        let remote_models = self.models_manager.try_get_raw_remote_models().ok();
        // Configured third-party providers may not have been persisted in the
        // model registry yet. Seed a minimal editable entry so the model
        // manager can expose the active model and accept subsequent edits.
        let active_model = self.config.model.clone();
        for (provider_id, provider_info) in &self.config.model_providers {
            let Some(model_id) = (provider_id == &self.config.model_provider_id)
                .then(|| active_model.clone())
                .flatten()
            else {
                continue;
            };
            let provider = registry
                .providers
                .entry(provider_id.clone())
                .or_insert_with(|| {
                    provider_config_for_model(provider_info.name.clone(), model_id.clone())
                });
            if !provider.models.contains_key(&model_id) {
                let info = model_info_from_provider_catalog_slug(&model_id, &provider.display_name);
                provider
                    .models
                    .insert(model_id, ManagedModel { info, prices: None });
            }
        }
        let deepgram_provider_id = self.deepgram_credential_provider_id();
        let mut providers = Vec::with_capacity(registry.providers.len());
        for (provider_id, provider) in registry.providers {
            let api_key_configured = self.provider_has_api_key(&provider_id)?;
            let oauth_supported = matches!(
                provider_id.as_str(),
                OPENAI_PROVIDER_ID | ANTHROPIC_PROVIDER_ID
            );
            let oauth_configured = self.provider_has_oauth(&provider_id)?;
            let models = provider
                .models
                .into_iter()
                .map(|(model_id, model)| {
                    let catalog_model = (provider_id == self.config.model_provider_id)
                        .then(|| {
                            remote_models.as_ref().and_then(|models| {
                                models.iter().find(|model| model.slug == model_id)
                            })
                        })
                        .flatten();
                    let info = catalog_model
                        .and_then(|discovered| {
                            self.registry
                                .configured_discovered_model(&provider_id, discovered)
                                .ok()
                        })
                        .unwrap_or(model.info);
                    let context_window = info.resolved_context_window().unwrap_or_default();
                    let auto_compact_token_limit =
                        info.auto_compact_token_limit().unwrap_or_default();
                    let resolved = resolve_instructions(
                        info.clone(),
                        catalog_model,
                        &self.config.to_models_manager_config(),
                        Some(&provider.display_name),
                        None,
                    );
                    let base_instructions =
                        load_prompt_override(&self.config.xkodr_home, &provider_id, &model_id)
                            .unwrap_or(resolved.base_instructions);
                    ManagedModelSettings {
                        id: model_id,
                        display_name: info.display_name,
                        context_window,
                        max_context_window: info.max_context_window.unwrap_or(context_window),
                        auto_compact_token_limit,
                        base_instructions,
                        supported_reasoning_efforts: info
                            .supported_reasoning_levels
                            .into_iter()
                            .map(|preset| preset.effort)
                            .collect(),
                    }
                })
                .collect();
            let mut accounts = self.provider_accounts(&provider_id)?;
            if let Some(selections) = &session_selections {
                if let Some((account_id, kind)) = selections.get(&provider_id) {
                    for account in &mut accounts {
                        account.session_active = account.id == *account_id
                            && match account.kind {
                                ManagedProviderAccountKind::ApiKey => kind == "apiKey",
                                ManagedProviderAccountKind::Oauth => kind == "oauth",
                            };
                    }
                } else {
                    for account in &mut accounts {
                        account.session_active = account.active;
                    }
                }
            }
            providers.push(ManagedProviderSettings {
                id: provider_id.clone(),
                display_name: provider.display_name,
                default_model: provider.default_model,
                fast_model: provider.fast_model,
                default_reasoning_effort: provider.default_reasoning_effort,
                api_key_configured,
                oauth_supported,
                oauth_configured,
                session_account_selection_supported: provider_id != AMAZON_BEDROCK_PROVIDER_ID
                    && !self
                        .config
                        .model_providers
                        .get(&provider_id)
                        .is_some_and(|provider_info| provider_info.is_amazon_bedrock()),
                accounts,
                models,
            });
        }
        providers.push(ManagedProviderSettings {
            id: deepgram_provider_id.clone(),
            display_name: super::DEEPGRAM_CREDENTIAL_DISPLAY_NAME.to_string(),
            default_model: String::new(),
            fast_model: String::new(),
            default_reasoning_effort: ReasoningEffort::None,
            api_key_configured: self
                .credentials
                .has_deepgram_voice_api_key()
                .map_err(credential_error)?,
            oauth_supported: false,
            oauth_configured: false,
            session_account_selection_supported: false,
            accounts: {
                let mut accounts = self.provider_accounts(&deepgram_provider_id)?;
                if let Some(selections) = &session_selections {
                    if let Some((account_id, kind)) = selections.get(&deepgram_provider_id) {
                        for account in &mut accounts {
                            account.session_active = account.id == *account_id && kind == "apiKey";
                        }
                    } else {
                        for account in &mut accounts {
                            account.session_active = account.active;
                        }
                    }
                }
                accounts
            },
            models: Vec::new(),
        });
        Ok(ModelManagerReadResponse { providers })
    }

    pub(crate) fn update(
        &self,
        params: ModelManagerUpdateParams,
    ) -> Result<ModelManagerUpdateResponse, JSONRPCErrorError> {
        match params {
            ModelManagerUpdateParams::ProviderDefaults {
                provider_id,
                default_model,
                fast_model,
                default_reasoning_effort,
            } => {
                let mut registry = self.registry.snapshot();
                ensure_provider_config(&mut registry, &self.config, &provider_id);
                let provider = provider_mut(&mut registry, &provider_id).map_err(registry_error)?;
                provider.default_model = default_model;
                provider.fast_model = fast_model;
                provider.default_reasoning_effort = default_reasoning_effort;
                self.registry
                    .pin_provider_defaults(&provider_id, provider.clone())
                    .map_err(registry_error)?;
            }
            ModelManagerUpdateParams::ModelSettings {
                provider_id,
                model_id,
                context_window,
                max_context_window,
                auto_compact_token_limit,
                base_instructions,
            } => {
                let default_instructions =
                    self.instructions_without_prompt_override(&provider_id, &model_id);
                let mut registry = self.registry.snapshot();
                ensure_provider_config(&mut registry, &self.config, &provider_id);
                let provider = provider_mut(&mut registry, &provider_id).map_err(registry_error)?;
                let model = provider.models.get_mut(&model_id).ok_or_else(|| {
                    registry_error(io::Error::new(
                        io::ErrorKind::NotFound,
                        format!("provider `{provider_id}` has no model `{model_id}`"),
                    ))
                })?;
                model.info.context_window = Some(context_window);
                model.info.max_context_window = Some(max_context_window);
                model.info.auto_compact_token_limit = Some(auto_compact_token_limit);
                self.registry
                    .pin_model_context(&provider_id, &model_id, provider.clone())
                    .map_err(registry_error)?;
                self.update_prompt_override(
                    &provider_id,
                    &model_id,
                    &base_instructions,
                    &default_instructions,
                )
                .map_err(registry_error)?;
            }
        }
        Ok(ModelManagerUpdateResponse {})
    }

    fn instructions_without_prompt_override(&self, provider_id: &str, model_id: &str) -> String {
        let registry = self.registry.snapshot();
        let provider_display_name = registry
            .provider(provider_id)
            .map(|provider| provider.display_name.as_str())
            .or_else(|| {
                self.config
                    .model_providers
                    .get(provider_id)
                    .map(|provider| provider.name.as_str())
            })
            .unwrap_or(provider_id);
        let model = registry
            .provider(provider_id)
            .and_then(|provider| provider.models.get(model_id))
            .map(|model| model.info.clone())
            .unwrap_or_else(|| {
                model_info_from_provider_catalog_slug(model_id, provider_display_name)
            });
        let catalog_model = (provider_id == self.config.model_provider_id)
            .then(|| {
                self.models_manager
                    .try_get_raw_remote_models()
                    .ok()
                    .and_then(|models| {
                        models
                            .into_iter()
                            .find(|catalog_model| catalog_model.slug == model_id)
                    })
            })
            .flatten();
        resolve_instructions(
            model,
            catalog_model.as_ref(),
            &self.config.to_models_manager_config(),
            Some(provider_display_name),
            None,
        )
        .base_instructions
    }

    fn update_prompt_override(
        &self,
        provider_id: &str,
        model_id: &str,
        base_instructions: &str,
        default_instructions: &str,
    ) -> io::Result<()> {
        let prompt_path = prompt_override_path(&self.config.xkodr_home, provider_id, model_id);
        if load_prompt_override(&self.config.xkodr_home, provider_id, model_id).as_deref()
            == Some(base_instructions)
        {
            return Ok(());
        }
        if base_instructions.trim().is_empty() || base_instructions == default_instructions {
            if prompt_path.exists() {
                std::fs::remove_file(prompt_path)?;
            }
            return Ok(());
        }
        let prompt_directory = prompt_path.parent().ok_or_else(|| {
            io::Error::other(format!(
                "prompt override path `{}` has no parent",
                prompt_path.display()
            ))
        })?;
        std::fs::create_dir_all(prompt_directory)?;
        std::fs::write(prompt_path, base_instructions)
    }

    fn provider_accounts(
        &self,
        provider_id: &str,
    ) -> Result<Vec<ManagedProviderAccount>, JSONRPCErrorError> {
        if provider_id == self.deepgram_credential_provider_id() {
            return self
                .credentials
                .list_deepgram_accounts()
                .map(|accounts| {
                    accounts
                        .into_iter()
                        .map(|account| ManagedProviderAccount {
                            id: account.name.clone(),
                            name: account.name,
                            active: account.active,
                            session_active: false,
                            kind: ManagedProviderAccountKind::ApiKey,
                        })
                        .collect()
                })
                .map_err(credential_error);
        }
        if provider_id == OPENAI_PROVIDER_ID {
            return self
                .auth_manager
                .list_accounts()
                .map(|accounts| {
                    accounts
                        .into_iter()
                        .map(|account| ManagedProviderAccount {
                            id: account.name.clone(),
                            name: account.name,
                            active: account.active,
                            session_active: false,
                            kind: match account.kind {
                                OpenAiAccountKind::ApiKey => ManagedProviderAccountKind::ApiKey,
                                OpenAiAccountKind::OAuth => ManagedProviderAccountKind::Oauth,
                            },
                        })
                        .collect()
                })
                .map_err(credential_error);
        }
        let oauth = if provider_id == ANTHROPIC_PROVIDER_ID {
            list_anthropic_oauth_accounts(&anthropic_accounts_directory(&self.config.xkodr_home))
                .map_err(credential_error)?
        } else {
            Vec::new()
        };
        let oauth_active = oauth.iter().any(|account| account.active);
        let mut accounts: Vec<_> = self
            .credentials
            .list_api_key_accounts(provider_id)
            .map_err(credential_error)?
            .into_iter()
            .map(|account| ManagedProviderAccount {
                id: account.name.clone(),
                name: account.name,
                kind: ManagedProviderAccountKind::ApiKey,
                active: account.active && !oauth_active,
                session_active: false,
            })
            .collect();
        accounts.extend(oauth.into_iter().map(|account| ManagedProviderAccount {
            id: account.id,
            name: account.name,
            kind: ManagedProviderAccountKind::Oauth,
            active: account.active,
            session_active: false,
        }));
        Ok(accounts)
    }

    pub(crate) async fn select_account(
        &self,
        params: ModelProviderAccountSelectParams,
    ) -> Result<ModelProviderAccountSelectResponse, JSONRPCErrorError> {
        if params.use_shared {
            let thread_id = params
                .thread_id
                .as_deref()
                .ok_or_else(|| invalid_params("threadId is required to clear a session account"))?;
            let thread_id =
                ThreadId::from_string(thread_id).map_err(|_| invalid_params("invalid threadId"))?;
            let thread = self
                .thread_manager
                .get_thread(thread_id)
                .await
                .map_err(|_| invalid_params("thread not found"))?;
            thread
                .set_provider_account_selection(&params.provider_id, None)
                .await
                .map_err(|error| internal_error(error.to_string()))?;
            return Ok(ModelProviderAccountSelectResponse {});
        }
        if !self
            .provider_accounts(&params.provider_id)?
            .iter()
            .any(|account| account.id == params.account_id && account.kind == params.kind)
        {
            return Err(invalid_params("account not found for provider and kind"));
        }
        if matches!(
            (self.config.forced_login_method, params.kind),
            (
                Some(ForcedLoginMethod::Chatgpt),
                ManagedProviderAccountKind::ApiKey
            ) | (
                Some(ForcedLoginMethod::Api),
                ManagedProviderAccountKind::Oauth
            )
        ) && params.provider_id == OPENAI_PROVIDER_ID
        {
            return Err(invalid_params(
                "account type is disabled by the forced login method",
            ));
        }
        if let Some(thread_id) = params.thread_id.as_deref() {
            if params.provider_id == self.deepgram_credential_provider_id() {
                return Err(invalid_params(
                    "session account selection is not supported for Deepgram",
                ));
            }
            if params.provider_id == AMAZON_BEDROCK_PROVIDER_ID
                || self
                    .config
                    .model_providers
                    .get(&params.provider_id)
                    .is_some_and(|provider_info| provider_info.is_amazon_bedrock())
            {
                return Err(invalid_params(
                    "session account selection is not supported for Amazon Bedrock",
                ));
            }
            let thread_id =
                ThreadId::from_string(thread_id).map_err(|_| invalid_params("invalid threadId"))?;
            let thread = self
                .thread_manager
                .get_thread(thread_id)
                .await
                .map_err(|_| invalid_params("thread not found"))?;
            let kind = match params.kind {
                ManagedProviderAccountKind::ApiKey => "apiKey",
                ManagedProviderAccountKind::Oauth => "oauth",
            };
            thread
                .set_provider_account_selection(
                    &params.provider_id,
                    Some((&params.account_id, kind)),
                )
                .await
                .map_err(|error| internal_error(error.to_string()))?;
            return Ok(ModelProviderAccountSelectResponse {});
        }
        let _guard = self.anthropic_oauth_operation_lock.lock().await;
        if params.provider_id == ANTHROPIC_PROVIDER_ID {
            cancel_active_anthropic_oauth_login(&self.anthropic_oauth_login_state).await;
        }
        if params.provider_id == self.deepgram_credential_provider_id() {
            self.credentials
                .switch_deepgram_account(&params.account_id)
                .map_err(credential_error)?;
            return Ok(ModelProviderAccountSelectResponse {});
        }
        if params.provider_id == OPENAI_PROVIDER_ID {
            self.auth_manager
                .switch_account(
                    &params.account_id,
                    match params.kind {
                        ManagedProviderAccountKind::ApiKey => OpenAiAccountKind::ApiKey,
                        ManagedProviderAccountKind::Oauth => OpenAiAccountKind::OAuth,
                    },
                )
                .await
                .map_err(credential_error)?;
            return Ok(ModelProviderAccountSelectResponse {});
        }
        match params.kind {
            ManagedProviderAccountKind::ApiKey => {
                if params.provider_id == ANTHROPIC_PROVIDER_ID {
                    with_anthropic_oauth_api_key_switch(
                        &anthropic_accounts_directory(&self.config.xkodr_home),
                        || {
                            self.credentials
                                .switch_api_key_account(&params.provider_id, &params.account_id)
                        },
                    )
                    .map_err(credential_error)?;
                } else {
                    self.credentials
                        .switch_api_key_account(&params.provider_id, &params.account_id)
                        .map_err(credential_error)?;
                }
            }
            ManagedProviderAccountKind::Oauth if params.provider_id == ANTHROPIC_PROVIDER_ID => {
                select_anthropic_oauth_account(
                    &anthropic_accounts_directory(&self.config.xkodr_home),
                    &params.account_id,
                )
                .map_err(credential_error)?;
            }
            ManagedProviderAccountKind::Oauth => {
                return Err(invalid_params(
                    "OAuth account selection is not supported for this provider",
                ));
            }
        }
        Ok(ModelProviderAccountSelectResponse {})
    }

    pub(crate) async fn set_api_key(
        &self,
        params: ModelProviderApiKeySetParams,
    ) -> Result<ModelProviderApiKeySetResponse, JSONRPCErrorError> {
        let deepgram_provider = params.provider_id == self.deepgram_credential_provider_id();
        if params.provider_id == OPENAI_PROVIDER_ID {
            if matches!(
                self.config.forced_login_method,
                Some(ForcedLoginMethod::Chatgpt)
            ) {
                return Err(invalid_params("API key login is disabled"));
            }
            let name = params
                .account_name
                .as_deref()
                .ok_or_else(|| invalid_params("accountName is required for OpenAI"))?;
            let home = self
                .auth_manager
                .account_home(name)
                .map_err(credential_error)?;
            if let Err(error) = login_with_api_key(
                &home,
                &params.api_key,
                self.config.cli_auth_credentials_store_mode,
                self.config.auth_keyring_backend_kind(),
            ) {
                self.auth_manager
                    .discard_pending_account(&home)
                    .map_err(credential_error)?;
                return Err(credential_error(error));
            }
            if let Err(error) = self.auth_manager.add_account(name, &home).await {
                self.auth_manager
                    .discard_pending_account(&home)
                    .map_err(credential_error)?;
                return Err(credential_error(error));
            }
            return Ok(ModelProviderApiKeySetResponse {});
        }
        self.require_external_provider(&params.provider_id)?;
        if deepgram_provider {
            if let Some(name) = params.account_name.as_deref() {
                self.credentials
                    .set_named_deepgram_api_key(name, &params.api_key)
            } else {
                self.credentials.set_deepgram_voice_api_key(&params.api_key)
            }
            .map_err(credential_error)?;
        } else if params.provider_id == ANTHROPIC_PROVIDER_ID {
            let _operation_guard = self.anthropic_oauth_operation_lock.lock().await;
            cancel_active_anthropic_oauth_login(&self.anthropic_oauth_login_state).await;
            with_anthropic_oauth_api_key_switch(
                &anthropic_accounts_directory(&self.config.xkodr_home),
                || {
                    if let Some(name) = params.account_name.as_deref() {
                        self.credentials.set_named_api_key(
                            &params.provider_id,
                            name,
                            &params.api_key,
                        )
                    } else {
                        self.credentials
                            .set_api_key(&params.provider_id, &params.api_key)
                    }
                },
            )
            .map_err(credential_error)?;
        } else {
            if let Some(name) = params.account_name.as_deref() {
                self.credentials
                    .set_named_api_key(&params.provider_id, name, &params.api_key)
            } else {
                self.credentials
                    .set_api_key(&params.provider_id, &params.api_key)
            }
            .map_err(credential_error)?;
        }
        Ok(ModelProviderApiKeySetResponse {})
    }

    pub(crate) async fn delete_api_key(
        &self,
        params: ModelProviderApiKeyDeleteParams,
    ) -> Result<ModelProviderApiKeyDeleteResponse, JSONRPCErrorError> {
        let deepgram_provider = params.provider_id == self.deepgram_credential_provider_id();
        let account_id = if params.account_id.is_some() {
            params.account_id.clone()
        } else if params.provider_id == OPENAI_PROVIDER_ID {
            self.provider_accounts(&params.provider_id)?
                .into_iter()
                .find(|account| {
                    account.active && account.kind == ManagedProviderAccountKind::ApiKey
                })
                .map(|account| account.id)
        } else if deepgram_provider {
            self.credentials
                .list_deepgram_accounts()
                .map_err(credential_error)?
                .into_iter()
                .find(|account| account.active)
                .map(|account| account.name)
        } else {
            self.credentials
                .list_api_key_accounts(&params.provider_id)
                .map_err(credential_error)?
                .into_iter()
                .find(|account| account.active)
                .map(|account| account.name)
        };
        if let Some(account_id) = account_id.as_deref() {
            let accounts = self.provider_accounts(&params.provider_id)?;
            if !accounts.iter().any(|account| {
                account.id == account_id && account.kind == ManagedProviderAccountKind::ApiKey
            }) {
                return Ok(ModelProviderApiKeyDeleteResponse { deleted: false });
            }
            if accounts.len() > 1
                && accounts.iter().any(|account| {
                    account.id == account_id
                        && account.kind == ManagedProviderAccountKind::ApiKey
                        && account.active
                })
            {
                return Err(invalid_params(
                    "select another account before deleting the active account",
                ));
            }
        }
        if params.provider_id == OPENAI_PROVIDER_ID {
            let Some(account_id) = account_id else {
                return Ok(ModelProviderApiKeyDeleteResponse { deleted: false });
            };
            let deleted = self
                .auth_manager
                .delete_account(&account_id)
                .await
                .map_err(credential_error)?;
            return Ok(ModelProviderApiKeyDeleteResponse { deleted });
        }
        self.require_external_provider(&params.provider_id)?;
        let deleted = if deepgram_provider {
            if let Some(account_id) = account_id {
                self.credentials
                    .delete_named_deepgram_api_key(&account_id)
                    .map_err(credential_error)?
            } else {
                false
            }
        } else if let Some(account_id) = account_id {
            self.credentials
                .delete_named_api_key(&params.provider_id, &account_id)
                .map_err(credential_error)?
        } else {
            false
        };
        Ok(ModelProviderApiKeyDeleteResponse { deleted })
    }

    pub(crate) async fn delete_oauth(
        &self,
        params: ModelProviderOauthDeleteParams,
    ) -> Result<ModelProviderOauthDeleteResponse, JSONRPCErrorError> {
        let accounts = self.provider_accounts(&params.provider_id)?;
        let oauth_accounts: Vec<_> = accounts
            .iter()
            .filter(|account| account.kind == ManagedProviderAccountKind::Oauth)
            .collect();
        let account_id = if let Some(account_id) = params.account_id {
            Some(account_id)
        } else if oauth_accounts.len() > 1 {
            return Err(invalid_params(
                "accountId is required when multiple OAuth accounts exist",
            ));
        } else {
            oauth_accounts.first().map(|account| account.id.clone())
        };
        if let Some(account_id) = account_id.as_deref() {
            let Some(account) = oauth_accounts
                .iter()
                .find(|account| account.id == account_id)
            else {
                return Ok(ModelProviderOauthDeleteResponse { deleted: false });
            };
            if accounts.len() > 1 && account.active {
                return Err(invalid_params(
                    "select another account before deleting the active account",
                ));
            }
        }
        if params.provider_id == OPENAI_PROVIDER_ID {
            let account_id =
                account_id.ok_or_else(|| invalid_params("accountId is required for OpenAI"))?;
            let deleted = self
                .auth_manager
                .delete_account(&account_id)
                .await
                .map_err(credential_error)?;
            return Ok(ModelProviderOauthDeleteResponse { deleted });
        }
        self.require_external_provider(&params.provider_id)?;
        if params.provider_id != ANTHROPIC_PROVIDER_ID {
            return Err(invalid_params(
                "modelProvider/oauth/delete currently supports only Anthropic",
            ));
        }
        let _operation_guard = self.anthropic_oauth_operation_lock.lock().await;
        cancel_active_anthropic_oauth_login(&self.anthropic_oauth_login_state).await;
        let mut oauth_login_state = self
            .anthropic_oauth_login_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        oauth_login_state.generation += 1;
        let directory = anthropic_accounts_directory(&self.config.xkodr_home);
        let deleted = if let Some(account_id) = account_id {
            delete_anthropic_oauth_account(&directory, &account_id).map_err(credential_error)?
        } else {
            false
        };
        drop(oauth_login_state);
        Ok(ModelProviderOauthDeleteResponse { deleted })
    }

    pub(crate) async fn start_oauth(
        &self,
        params: ModelProviderOauthStartParams,
    ) -> Result<ModelProviderOauthStartResponse, JSONRPCErrorError> {
        if params.provider_id != ANTHROPIC_PROVIDER_ID {
            return Err(invalid_params(
                "modelProvider/oauth/start currently supports only Anthropic",
            ));
        }
        let _operation_guard = self.anthropic_oauth_operation_lock.lock().await;
        let accounts_directory = anthropic_accounts_directory(&self.config.xkodr_home);
        let selection_generation =
            anthropic_oauth_selection_generation(&accounts_directory).map_err(credential_error)?;
        let (login, oauth_login_generation, auth_url) = {
            let mut oauth_login_state = self
                .anthropic_oauth_login_state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(auth_url) = &oauth_login_state.active_auth_url {
                return Ok(ModelProviderOauthStartResponse {
                    auth_url: auth_url.clone(),
                });
            }
            let login = AnthropicOAuthBrowserLogin::start().map_err(|error| {
                internal_error(format!("failed to start Anthropic OAuth: {error}"))
            })?;
            oauth_login_state.generation += 1;
            let oauth_login_generation = oauth_login_state.generation;
            let auth_url = login.auth_url().to_string();
            oauth_login_state.active_auth_url = Some(auth_url.clone());
            oauth_login_state.active_cancellation = Some(login.cancellation_handle());
            (login, oauth_login_generation, auth_url)
        };
        let transport = RouteAwareAuthHttpTransport::new(self.config.http_client_factory());
        let account_name = params.account_name;
        let oauth_login_state = Arc::clone(&self.anthropic_oauth_login_state);
        tokio::spawn(async move {
            match login.complete(&transport).await {
                Ok(credential) => {
                    match complete_anthropic_oauth_login(
                        &accounts_directory,
                        account_name.as_deref(),
                        &oauth_login_state,
                        oauth_login_generation,
                        selection_generation,
                        &credential,
                    ) {
                        Ok(true) => {}
                        Ok(false) => {
                            tracing::info!("ignored stale Anthropic OAuth login completion");
                        }
                        Err(error) => {
                            tracing::warn!("failed to complete Anthropic OAuth login: {error}");
                        }
                    }
                }
                Err(error) => {
                    clear_active_anthropic_oauth_login(&oauth_login_state, oauth_login_generation);
                    tracing::warn!("Anthropic OAuth login failed: {error}");
                }
            }
        });
        Ok(ModelProviderOauthStartResponse { auth_url })
    }

    fn provider_has_api_key(&self, provider_id: &str) -> Result<bool, JSONRPCErrorError> {
        if provider_id == OPENAI_PROVIDER_ID {
            return Ok(matches!(
                self.auth_manager.auth_cached(),
                Some(XkodrAuth::ApiKey(_))
            ));
        }
        self.credentials
            .has_api_key(provider_id)
            .map_err(credential_error)
    }

    fn provider_has_oauth(&self, provider_id: &str) -> Result<bool, JSONRPCErrorError> {
        if provider_id == OPENAI_PROVIDER_ID {
            return Ok(matches!(
                self.auth_manager.auth_cached(),
                Some(XkodrAuth::Chatgpt(_)) | Some(XkodrAuth::ChatgptAuthTokens(_))
            ));
        }
        if provider_id != ANTHROPIC_PROVIDER_ID {
            return Ok(false);
        }
        let loaded = load_anthropic_oauth_credentials(&anthropic_accounts_directory(
            &self.config.xkodr_home,
        ))
        .map_err(|error| {
            internal_error(format!(
                "failed to read Anthropic OAuth credentials: {error}"
            ))
        })?;
        Ok(!loaded.accounts.is_empty())
    }

    fn require_external_provider(&self, provider_id: &str) -> Result<(), JSONRPCErrorError> {
        if provider_id == OPENAI_PROVIDER_ID {
            return Err(invalid_params(
                "use account/login/start or account/logout for OpenAI credentials",
            ));
        }
        if provider_id == self.deepgram_credential_provider_id() {
            return Ok(());
        }
        let registry = self.registry.snapshot();
        if registry.provider(provider_id).is_none()
            && !self.config.model_providers.contains_key(provider_id)
        {
            return Err(invalid_params(format!(
                "unknown model provider `{provider_id}`"
            )));
        }
        Ok(())
    }

    fn deepgram_credential_provider_id(&self) -> String {
        let registry = self.registry.snapshot();
        super::deepgram_credential_provider_id(&self.config, registry.providers.keys().cloned())
    }
}

fn ensure_provider_config(registry: &mut ModelRegistry, config: &Config, provider_id: &str) {
    if registry.providers.contains_key(provider_id) {
        return;
    }
    let Some(provider_info) = config.model_providers.get(provider_id) else {
        return;
    };
    let Some(model_id) = (provider_id == config.model_provider_id)
        .then(|| config.model.clone())
        .flatten()
    else {
        return;
    };
    registry.providers.insert(
        provider_id.to_string(),
        provider_config_for_model(provider_info.name.clone(), model_id),
    );
}

fn provider_config_for_model(display_name: String, model_id: String) -> ProviderModelConfig {
    let mut info = model_info_from_provider_catalog_slug(&model_id, &display_name);
    info.supported_reasoning_levels = vec![ReasoningEffortPreset {
        effort: ReasoningEffort::None,
        description: "No reasoning budget".to_string(),
    }];
    info.default_reasoning_level = Some(ReasoningEffort::None);
    let model = ManagedModel {
        info: info.clone(),
        prices: None,
    };
    ProviderModelConfig {
        display_name,
        default_model: model_id.clone(),
        fast_model: model_id.clone(),
        default_reasoning_effort: ReasoningEffort::None,
        template: ManagedModel {
            info: model_info_from_provider_catalog_slug("*", &info.display_name),
            prices: None,
        },
        models: BTreeMap::from([(model_id, model)]),
    }
}

fn complete_anthropic_oauth_login(
    accounts_directory: &std::path::Path,
    account_name: Option<&str>,
    oauth_login_state: &Mutex<AnthropicOauthLoginState>,
    oauth_login_generation: u64,
    selection_generation: u64,
    credential: &AnthropicOAuthCredential,
) -> io::Result<bool> {
    let mut oauth_login_state = oauth_login_state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if oauth_login_state.generation != oauth_login_generation {
        return Ok(false);
    }
    oauth_login_state.active_auth_url = None;
    oauth_login_state.active_cancellation = None;

    store_anthropic_oauth_credential_named_if_generation(
        accounts_directory,
        account_name.unwrap_or(&credential.email),
        credential,
        selection_generation,
    )?;
    drop(oauth_login_state);
    Ok(true)
}

fn clear_active_anthropic_oauth_login(
    oauth_login_state: &Mutex<AnthropicOauthLoginState>,
    oauth_login_generation: u64,
) {
    let mut oauth_login_state = oauth_login_state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if oauth_login_state.generation == oauth_login_generation {
        oauth_login_state.active_auth_url = None;
        oauth_login_state.active_cancellation = None;
    }
}

async fn cancel_active_anthropic_oauth_login(oauth_login_state: &Mutex<AnthropicOauthLoginState>) {
    let cancellation = {
        let mut oauth_login_state = oauth_login_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        oauth_login_state.generation += 1;
        oauth_login_state.active_auth_url = None;
        oauth_login_state.active_cancellation.take()
    };
    if let Some(cancellation) = cancellation {
        cancellation.cancel().await;
    }
}

fn provider_mut<'a>(
    registry: &'a mut ModelRegistry,
    provider_id: &str,
) -> io::Result<&'a mut xkodr_models_manager::registry::ProviderModelConfig> {
    registry.provider_mut(provider_id).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("unknown model provider `{provider_id}`"),
        )
    })
}

fn anthropic_accounts_directory(xkodr_home: &std::path::Path) -> PathBuf {
    ANTHROPIC_ACCOUNTS_PATH
        .into_iter()
        .fold(xkodr_home.to_path_buf(), |path, component| {
            path.join(component)
        })
}

fn registry_error(error: io::Error) -> JSONRPCErrorError {
    match error.kind() {
        io::ErrorKind::InvalidData | io::ErrorKind::InvalidInput | io::ErrorKind::NotFound => {
            invalid_params(error.to_string())
        }
        _ => internal_error(format!("failed to update model settings: {error}")),
    }
}

fn credential_error(error: io::Error) -> JSONRPCErrorError {
    match error.kind() {
        io::ErrorKind::InvalidInput => invalid_params(error.to_string()),
        _ => internal_error(format!("failed to update provider credentials: {error}")),
    }
}

use std::fmt;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;

use tokio::sync::OnceCell;
use xkodr_api::Provider;
use xkodr_api::SharedAuthProvider;
use xkodr_http_client::HttpClientFactory;
use xkodr_login::AuthManager;
use xkodr_login::OpenAiAccountKind;
use xkodr_login::XkodrAuth;
use xkodr_model_provider_info::ModelProviderInfo;
use xkodr_models_manager::manager::ModelsEndpointClient;
use xkodr_models_manager::manager::ModelsEndpointFuture;
use xkodr_models_manager::manager::OpenAiModelsManager;
use xkodr_models_manager::manager::SharedModelsManager;
use xkodr_protocol::account::ProviderAccount;
use xkodr_protocol::error::EnvVarError;
use xkodr_protocol::error::Result;
use xkodr_protocol::error::XkodrErr;
use xkodr_protocol::openai_models::ModelInfo;
use xkodr_protocol::openai_models::ModelsResponse;
use xkodr_provider_anthropic::ANTHROPIC_OAUTH_TOKEN_ENDPOINT;
use xkodr_provider_anthropic::AnthropicAccountPool;
use xkodr_provider_anthropic::AnthropicCredentialLoad;
use xkodr_provider_anthropic::AnthropicOAuthAuthProvider;
use xkodr_provider_anthropic::ClaudeCodeVersionCache;
use xkodr_provider_anthropic::anthropic_oauth_selection_is_explicit;
use xkodr_provider_anthropic::load_anthropic_oauth_credentials;
use xkodr_provider_anthropic::selected_anthropic_oauth_account;
use xkodr_utils_home_dir::find_xkodr_home;

use crate::anthropic_api_key_auth_provider::AnthropicApiKeyAuthProvider;
use crate::provider::ConfiguredModelProvider;
use crate::provider::ModelProvider;
use crate::provider::ModelProviderFuture;
use crate::provider::ProviderAccountResult;
use crate::provider::ProviderAccountState;
use crate::provider::ProviderCapabilities;

const ANTHROPIC_API_KEY_ENV: &str = "ANTHROPIC_API_KEY";
const ANTHROPIC_ACCOUNTS_PATH: [&str; 3] = ["providers", "anthropic", "accounts"];

#[derive(Clone)]
pub(crate) struct AnthropicModelProvider {
    configured: ConfiguredModelProvider,
    account_override: Option<(String, OpenAiAccountKind)>,
    oauth_accounts: Arc<Mutex<CachedOAuthAccounts>>,
    credential_directory: Option<PathBuf>,
    claude_code_version_cache: Option<ClaudeCodeVersionCache>,
}

impl fmt::Debug for AnthropicModelProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AnthropicModelProvider")
            .field("configured", &self.configured)
            .field(
                "api_key_configured",
                &self.configured.provider_api_key().ok().flatten().is_some(),
            )
            .field(
                "oauth_accounts",
                &self
                    .oauth_accounts
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .accounts,
            )
            .field("credential_directory", &self.credential_directory)
            .finish()
    }
}

#[derive(Clone, Debug)]
enum OAuthAccounts {
    Ready(Arc<AnthropicAccountPool>),
    Unavailable(io::ErrorKind),
}

#[derive(Debug)]
struct CachedOAuthAccounts {
    loaded: Option<AnthropicCredentialLoad>,
    selected_account: Option<String>,
    selection_explicit: bool,
    accounts: OAuthAccounts,
}

impl AnthropicModelProvider {
    fn models_endpoint(&self) -> Arc<dyn ModelsEndpointClient> {
        Arc::new(AnthropicModelsEndpoint {
            provider: self.clone(),
            configured_endpoint: self.configured.models_endpoint(),
            endpoint: OnceCell::new(),
        })
    }

    async fn oauth_models_endpoint(&self) -> Option<Arc<dyn ModelsEndpointClient>> {
        if !self.uses_oauth() {
            return None;
        }
        if let Some(version_cache) = self.claude_code_version_cache.as_ref() {
            version_cache.refresh_and_wait().await;
        }
        let auth = self.oauth_auth().ok()?;
        let endpoint = crate::models_endpoint::OpenAiModelsEndpoint::new_with_api_key_source(
            self.info().clone(),
            /*auth_manager*/ None,
            /*api_key_source*/ None,
            Some(auth),
        );
        Some(Arc::new(endpoint))
    }

    pub(crate) fn new(
        provider_info: ModelProviderInfo,
        auth_manager: Option<Arc<AuthManager>>,
    ) -> Self {
        let credential_directory = credential_directory(auth_manager.as_ref());
        let configured = ConfiguredModelProvider::new(provider_info, auth_manager);
        Self::from_configured(configured, credential_directory, None)
    }

    pub(crate) fn new_for_configured_id(
        provider_id: String,
        provider_info: ModelProviderInfo,
        auth_manager: Option<Arc<AuthManager>>,
    ) -> Self {
        let credential_directory = credential_directory(auth_manager.as_ref());
        let configured = ConfiguredModelProvider::new_for_configured_id(
            provider_id,
            provider_info,
            auth_manager,
        );
        Self::from_configured(configured, credential_directory, None)
    }

    pub(crate) fn new_for_configured_id_with_account(
        provider_id: String,
        provider_info: ModelProviderInfo,
        auth_manager: Option<Arc<AuthManager>>,
        account_id: String,
        kind: OpenAiAccountKind,
    ) -> Self {
        let credential_directory = credential_directory(auth_manager.as_ref());
        let configured = ConfiguredModelProvider::new_for_configured_id_with_account(
            provider_id,
            provider_info,
            auth_manager,
            account_id.clone(),
            kind.clone(),
        );
        Self::from_configured(configured, credential_directory, Some((account_id, kind)))
    }

    fn from_configured(
        configured: ConfiguredModelProvider,
        credential_directory: io::Result<PathBuf>,
        account_override: Option<(String, OpenAiAccountKind)>,
    ) -> Self {
        let (credential_directory, unavailable_kind) = match credential_directory {
            Ok(directory) => (Some(directory), io::ErrorKind::NotFound),
            Err(error) => (None, error.kind()),
        };
        let claude_code_version_cache = credential_directory
            .as_deref()
            .and_then(std::path::Path::parent)
            .map(|directory| {
                let cache = ClaudeCodeVersionCache::new(directory.join("claude-code-version"));
                cache.refresh();
                cache
            });
        Self {
            configured,
            account_override,
            oauth_accounts: Arc::new(Mutex::new(CachedOAuthAccounts {
                loaded: None,
                selected_account: None,
                selection_explicit: false,
                accounts: OAuthAccounts::Unavailable(unavailable_kind),
            })),
            credential_directory,
            claude_code_version_cache,
        }
    }

    fn uses_oauth(&self) -> bool {
        let selected = self.explicitly_selected_oauth_account().unwrap_or(false);
        selected
            || (self.configured.provider_api_key().ok().flatten().is_none()
                && matches!(
                    self.current_oauth_accounts(),
                    OAuthAccounts::Ready(accounts) if accounts.account_count() > 0
                ))
    }

    fn explicitly_selected_oauth_account(&self) -> io::Result<bool> {
        if let Some((_, kind)) = &self.account_override {
            return Ok(matches!(kind, OpenAiAccountKind::OAuth));
        }
        let Some(directory) = self.credential_directory.as_deref() else {
            return Ok(false);
        };
        anthropic_oauth_selection_is_explicit(directory)
    }

    fn oauth_auth(&self) -> Result<SharedAuthProvider> {
        let oauth_accounts = self.current_oauth_accounts();
        let OAuthAccounts::Ready(accounts) = &oauth_accounts else {
            return Err(self.missing_credentials_error(&oauth_accounts));
        };
        let credential = accounts
            .select()
            .map_err(|_| self.missing_credentials_error(&oauth_accounts))?;
        Ok(Arc::new(AnthropicOAuthAuthProvider::new(
            credential,
            Arc::clone(accounts),
            ANTHROPIC_OAUTH_TOKEN_ENDPOINT.to_string(),
            self.claude_code_version_cache
                .clone()
                .ok_or_else(|| self.missing_credentials_error(&oauth_accounts))?,
        )))
    }

    fn current_oauth_accounts(&self) -> OAuthAccounts {
        let Some(directory) = self.credential_directory.as_deref() else {
            return self
                .oauth_accounts
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .accounts
                .clone();
        };
        let loaded = match load_anthropic_oauth_credentials(directory) {
            Ok(loaded) => loaded,
            Err(error) => return OAuthAccounts::Unavailable(error.kind()),
        };
        let selected = if let Some((account_id, OpenAiAccountKind::OAuth)) = &self.account_override
        {
            match loaded.accounts.iter().find(|account| {
                account
                    .source_path
                    .file_name()
                    .and_then(|name| name.to_str())
                    == Some(account_id)
            }) {
                Some(account) => account
                    .source_path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(str::to_string),
                None => return OAuthAccounts::Unavailable(io::ErrorKind::NotFound),
            }
        } else {
            match selected_anthropic_oauth_account(directory) {
                Ok(selected) => selected,
                Err(error) => return OAuthAccounts::Unavailable(error.kind()),
            }
        };
        let selection_explicit = match anthropic_oauth_selection_is_explicit(directory) {
            Ok(selection_explicit) => selection_explicit,
            Err(error) => return OAuthAccounts::Unavailable(error.kind()),
        };
        let mut cached = self
            .oauth_accounts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if cached.loaded.as_ref() != Some(&loaded)
            || cached.selected_account.as_ref() != selected.as_ref()
            || cached.selection_explicit != selection_explicit
        {
            cached.accounts = if selection_explicit && selected.is_none() {
                OAuthAccounts::Unavailable(io::ErrorKind::NotFound)
            } else {
                accounts_from_load(&loaded, selected.as_deref())
            };
            cached.loaded = Some(loaded);
            cached.selected_account = selected;
            cached.selection_explicit = selection_explicit;
        }
        cached.accounts.clone()
    }

    fn missing_credentials_error(&self, oauth_accounts: &OAuthAccounts) -> XkodrErr {
        match oauth_accounts {
            OAuthAccounts::Unavailable(kind) => XkodrErr::Io(io::Error::new(
                *kind,
                "failed to load Anthropic OAuth credentials",
            )),
            OAuthAccounts::Ready(_) => XkodrErr::EnvVar(EnvVarError {
                var: ANTHROPIC_API_KEY_ENV.to_string(),
                instructions: Some(match self.credential_directory.as_ref() {
                    Some(directory) => format!(
                        "Set {ANTHROPIC_API_KEY_ENV} or add an Anthropic OAuth account under {}.",
                        directory.display()
                    ),
                    None => format!(
                        "Set {ANTHROPIC_API_KEY_ENV} or configure an Anthropic OAuth account."
                    ),
                }),
            }),
        }
    }
}

impl ModelProvider for AnthropicModelProvider {
    fn info(&self) -> &ModelProviderInfo {
        self.configured.info()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            namespace_tools: self.info().namespace_tools,
            image_generation: false,
            web_search: false,
        }
    }

    fn auth_manager(&self) -> Option<Arc<AuthManager>> {
        None
    }

    fn auth(&self) -> ModelProviderFuture<'_, Option<XkodrAuth>> {
        Box::pin(async { None })
    }

    fn account_state(&self) -> ProviderAccountResult {
        Ok(ProviderAccountState {
            account: match &self.account_override {
                Some((_, OpenAiAccountKind::ApiKey)) => Some(ProviderAccount::ApiKey),
                Some((_, OpenAiAccountKind::OAuth)) => None,
                None => self
                    .configured
                    .provider_api_key()
                    .ok()
                    .flatten()
                    .map(|_| ProviderAccount::ApiKey),
            },
            requires_openai_auth: false,
        })
    }

    fn api_provider(&self) -> ModelProviderFuture<'_, Result<Provider>> {
        Box::pin(async move {
            let mut info = self.info().clone();
            if self.account_override.is_some() {
                info.env_key = None;
                info.experimental_bearer_token = None;
                info.auth = None;
            }
            let mut provider = info.to_api_provider(/*auth_mode*/ None)?;
            if self.uses_oauth() {
                provider
                    .query_params
                    .get_or_insert_default()
                    .insert("beta".to_string(), "true".to_string());
            }
            Ok(provider)
        })
    }

    fn api_auth(&self) -> ModelProviderFuture<'_, Result<SharedAuthProvider>> {
        Box::pin(async move {
            if self.explicitly_selected_oauth_account()? {
                if let Some(version_cache) = self.claude_code_version_cache.as_ref() {
                    version_cache.refresh_and_wait().await;
                }
                return self.oauth_auth();
            }
            match self.configured.provider_api_key()? {
                Some(api_key) => {
                    Ok(Arc::new(AnthropicApiKeyAuthProvider::new(api_key)) as SharedAuthProvider)
                }
                None => {
                    if let Some(version_cache) = self.claude_code_version_cache.as_ref() {
                        version_cache.refresh_and_wait().await;
                    }
                    self.oauth_auth()
                }
            }
        })
    }

    fn models_manager(
        &self,
        xkodr_home: PathBuf,
        config_model_catalog: Option<ModelsResponse>,
    ) -> SharedModelsManager {
        if config_model_catalog.is_some() {
            return self
                .configured
                .models_manager(xkodr_home, config_model_catalog);
        }
        Arc::new(OpenAiModelsManager::new(
            xkodr_home,
            self.models_endpoint(),
            self.configured.auth_manager(),
        ))
    }

    fn models_manager_without_cache(
        &self,
        config_model_catalog: Option<ModelsResponse>,
    ) -> SharedModelsManager {
        if config_model_catalog.is_some() {
            return self
                .configured
                .models_manager_without_cache(config_model_catalog);
        }
        Arc::new(OpenAiModelsManager::new_without_cache(
            self.models_endpoint(),
            self.configured.auth_manager(),
        ))
    }
}

struct AnthropicModelsEndpoint {
    provider: AnthropicModelProvider,
    configured_endpoint: Arc<dyn ModelsEndpointClient>,
    endpoint: OnceCell<Arc<dyn ModelsEndpointClient>>,
}

impl AnthropicModelsEndpoint {
    async fn endpoint(&self) -> Arc<dyn ModelsEndpointClient> {
        if let Some(endpoint) = self.endpoint.get() {
            return Arc::clone(endpoint);
        }
        let Some(endpoint) = self.provider.oauth_models_endpoint().await else {
            return Arc::clone(&self.configured_endpoint);
        };
        // Cache scope and fetch must keep the same OAuth account across awaits.
        Arc::clone(self.endpoint.get_or_init(|| async { endpoint }).await)
    }
}

impl fmt::Debug for AnthropicModelsEndpoint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AnthropicModelsEndpoint")
            .field("provider", &self.provider.info().name)
            .finish_non_exhaustive()
    }
}

impl ModelsEndpointClient for AnthropicModelsEndpoint {
    fn cache_scope(&self) -> ModelsEndpointFuture<'_, Result<Option<String>>> {
        Box::pin(async move { self.endpoint().await.cache_scope().await })
    }

    fn has_command_auth(&self) -> bool {
        self.configured_endpoint.has_command_auth()
    }

    fn has_authoritative_remote_catalog(&self) -> bool {
        self.configured_endpoint.has_authoritative_remote_catalog()
    }

    fn uses_xkodr_backend(&self) -> ModelsEndpointFuture<'_, bool> {
        Box::pin(async move { self.endpoint().await.uses_xkodr_backend().await })
    }

    fn list_models<'a>(
        &'a self,
        client_version: &'a str,
        http_client_factory: HttpClientFactory,
    ) -> ModelsEndpointFuture<'a, Result<(Vec<ModelInfo>, Option<String>)>> {
        Box::pin(async move {
            self.endpoint()
                .await
                .list_models(client_version, http_client_factory)
                .await
        })
    }
}

fn credential_directory(auth_manager: Option<&Arc<AuthManager>>) -> io::Result<PathBuf> {
    let home = match auth_manager {
        Some(auth_manager) => auth_manager.xkodr_home().to_path_buf(),
        None => find_xkodr_home()?.into_path_buf(),
    };
    Ok(ANTHROPIC_ACCOUNTS_PATH
        .into_iter()
        .fold(home, |path, component| path.join(component)))
}

pub(super) fn has_oauth_credentials(auth_manager: &Arc<AuthManager>) -> Result<bool> {
    let loaded = load_anthropic_oauth_credentials(&credential_directory(Some(auth_manager))?)?;
    Ok(!loaded.accounts.is_empty())
}

fn accounts_from_load(
    loaded: &AnthropicCredentialLoad,
    selected_id: Option<&str>,
) -> OAuthAccounts {
    if loaded.accounts.is_empty() && !loaded.failures.is_empty() {
        return OAuthAccounts::Unavailable(io::ErrorKind::InvalidData);
    }
    if !loaded.failures.is_empty() {
        tracing::warn!(
            invalid_credentials = loaded.failures.len(),
            "ignored invalid Anthropic OAuth credential files"
        );
    }
    let selected_path = selected_id.map(|id| {
        loaded
            .accounts
            .iter()
            .find(|account| {
                account
                    .source_path
                    .file_name()
                    .and_then(|name| name.to_str())
                    == Some(id)
            })
            .map(|account| account.source_path.clone())
            .unwrap_or_else(|| PathBuf::from(id))
    });
    match AnthropicAccountPool::new_with_selected_path(loaded.accounts.clone(), selected_path) {
        Ok(accounts) => OAuthAccounts::Ready(Arc::new(accounts)),
        Err(_) => OAuthAccounts::Unavailable(io::ErrorKind::InvalidData),
    }
}

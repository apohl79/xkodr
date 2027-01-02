use std::fmt;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use xkodr_api::ApiError;
use xkodr_api::Provider;
use xkodr_api::SharedAuthProvider;
use xkodr_login::AuthManager;
use xkodr_login::OpenAiAccountKind;
use xkodr_login::XkodrAuth;
use xkodr_model_provider_info::ModelProviderInfo;
use xkodr_model_provider_info::OPENAI_PROVIDER_ID;
use xkodr_model_provider_info::WireApi;
use xkodr_models_manager::manager::ModelsEndpointClient;
use xkodr_models_manager::manager::OpenAiModelsManager;
use xkodr_models_manager::manager::SharedModelsManager;
use xkodr_models_manager::manager::StaticModelsManager;
use xkodr_protocol::account::ProviderAccount;
use xkodr_protocol::error::XkodrErr;
use xkodr_protocol::openai_models::ModelsResponse;

use crate::amazon_bedrock::AmazonBedrockModelProvider;
use crate::anthropic::AnthropicModelProvider;
use crate::auth::ProviderAuthScope;
use crate::auth::ResolvedProviderAuth;
use crate::auth::auth_manager_for_provider;
use crate::auth::resolve_provider_auth;
use crate::auth::resolve_provider_auth_for_scope;
use crate::auth::resolve_provider_auth_with_api_key;
use crate::deepseek_models_endpoint::DeepSeekModelsEndpoint;
use crate::gemini_models_endpoint::GeminiModelsEndpoint;
use crate::models_endpoint::OpenAiModelsEndpoint;
use crate::provider_api_key::ProviderApiKeySource;

/// Optional provider-backed features that Xkodr may expose at runtime.
///
/// These capabilities are a provider-owned upper bound. Callers can disable
/// more functionality through normal config, but should not expose a feature
/// that the active provider marks unsupported here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderCapabilities {
    pub namespace_tools: bool,
    pub image_generation: bool,
    pub web_search: bool,
}

impl Default for ProviderCapabilities {
    fn default() -> Self {
        Self {
            namespace_tools: true,
            image_generation: true,
            web_search: true,
        }
    }
}

/// Current app-visible account state for a model provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderAccountState {
    pub account: Option<ProviderAccount>,
    pub requires_openai_auth: bool,
}

/// Error returned when a provider cannot construct its app-visible account state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderAccountError {
    MissingChatgptAccountDetails,
    UnsupportedBedrockApiKeyAuth,
}

impl fmt::Display for ProviderAccountError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingChatgptAccountDetails => {
                write!(f, "plan type is required for chatgpt authentication")
            }
            Self::UnsupportedBedrockApiKeyAuth => {
                write!(
                    f,
                    "Bedrock API key auth is only supported by the Amazon Bedrock model provider"
                )
            }
        }
    }
}

impl std::error::Error for ProviderAccountError {}

pub type ProviderAccountResult = std::result::Result<ProviderAccountState, ProviderAccountError>;

/// Runtime provider abstraction used by model execution.
///
/// Implementations own provider-specific behavior for a model backend. The
/// `ModelProviderInfo` returned by `info` is the serialized/configured provider
/// metadata used by the default OpenAI-compatible implementation.
pub trait ModelProvider: fmt::Debug + Send + Sync {
    /// Returns the configured provider metadata.
    fn info(&self) -> &ModelProviderInfo;

    /// Returns the provider-owned capability upper bounds.
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }

    /// Returns the provider-scoped auth manager, when this provider uses one.
    ///
    /// TODO(celia-oai): Make auth manager access internal to this crate so callers
    /// resolve provider-specific auth only through `ModelProvider`. We first need
    /// to think through whether Xkodr should have a unified provider-specific auth
    /// manager throughout the codebase; that is a larger refactor than this change.
    fn auth_manager(&self) -> Option<Arc<AuthManager>>;

    /// Returns the current provider-scoped auth value, if one is configured.
    fn auth(&self) -> ModelProviderFuture<'_, Option<XkodrAuth>>;

    /// Returns the current app-visible account state for this provider.
    fn account_state(&self) -> ProviderAccountResult;

    /// Maps an API client error into the provider's user-facing error representation.
    fn map_api_error(&self, error: ApiError) -> XkodrErr {
        xkodr_api::map_api_error(error)
    }

    /// Returns provider configuration adapted for the API client.
    fn api_provider(&self) -> ModelProviderFuture<'_, xkodr_protocol::error::Result<Provider>> {
        Box::pin(async move {
            let auth = self.auth().await;
            self.info()
                .to_api_provider(auth.as_ref().map(XkodrAuth::auth_mode))
        })
    }

    /// Returns the provider base URL that will be used at request time.
    fn runtime_base_url(
        &self,
    ) -> ModelProviderFuture<'_, xkodr_protocol::error::Result<Option<String>>> {
        Box::pin(async { Ok(self.info().base_url.clone()) })
    }

    /// Returns the auth provider used to attach request credentials.
    fn api_auth(
        &self,
    ) -> ModelProviderFuture<'_, xkodr_protocol::error::Result<SharedAuthProvider>> {
        Box::pin(async move {
            let auth = self.auth().await;
            resolve_provider_auth(auth.as_ref(), self.info())
        })
    }

    /// Returns request credentials, optionally scoped to a Xkodr session task.
    fn api_auth_for_scope(
        &self,
        scope: ProviderAuthScope,
    ) -> ModelProviderFuture<'_, xkodr_protocol::error::Result<ResolvedProviderAuth>> {
        Box::pin(async move {
            if !provider_uses_first_party_auth_path(self.info()) {
                return self.api_auth().await.map(ResolvedProviderAuth::new);
            }
            let auth = self.auth().await;
            resolve_provider_auth_for_scope(self.auth_manager(), auth.as_ref(), self.info(), scope)
                .await
        })
    }

    /// Creates the model manager implementation appropriate for this provider.
    fn models_manager(
        &self,
        xkodr_home: PathBuf,
        config_model_catalog: Option<ModelsResponse>,
    ) -> SharedModelsManager;

    /// Creates a model manager with caching disabled.
    ///
    /// Providers that fetch model catalogs should override this method. The default uses an
    /// authoritative in-memory catalog so hosted callers cannot accidentally write to disk.
    fn models_manager_without_cache(
        &self,
        config_model_catalog: Option<ModelsResponse>,
    ) -> SharedModelsManager {
        let model_catalog = config_model_catalog
            .or_else(|| xkodr_models_manager::bundled_models_response().ok())
            .unwrap_or_default();
        Arc::new(StaticModelsManager::new(self.auth_manager(), model_catalog))
    }
}

pub type ModelProviderFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Shared runtime model provider handle.
pub type SharedModelProvider = Arc<dyn ModelProvider>;

fn provider_uses_first_party_auth_path(provider: &ModelProviderInfo) -> bool {
    provider.requires_openai_auth
        && provider.env_key.is_none()
        && provider.experimental_bearer_token.is_none()
        && provider.auth.is_none()
        && provider.aws.is_none()
}

/// Creates the default runtime model provider for configured provider metadata.
pub fn create_model_provider(
    provider_info: ModelProviderInfo,
    auth_manager: Option<Arc<AuthManager>>,
) -> SharedModelProvider {
    if provider_info.is_amazon_bedrock() {
        Arc::new(AmazonBedrockModelProvider::new(provider_info, auth_manager))
    } else if provider_info.is_native_anthropic() {
        Arc::new(AnthropicModelProvider::new(provider_info, auth_manager))
    } else {
        Arc::new(ConfiguredModelProvider::new(provider_info, auth_manager))
    }
}

/// Creates a runtime model provider for a configured provider ID and metadata.
pub fn create_model_provider_for_configured_id(
    provider_id: String,
    provider_info: ModelProviderInfo,
    auth_manager: Option<Arc<AuthManager>>,
) -> SharedModelProvider {
    if provider_info.is_amazon_bedrock() {
        Arc::new(AmazonBedrockModelProvider::new(provider_info, auth_manager))
    } else if provider_info.is_native_anthropic() {
        Arc::new(AnthropicModelProvider::new_for_configured_id(
            provider_id,
            provider_info,
            auth_manager,
        ))
    } else {
        Arc::new(ConfiguredModelProvider::new_for_configured_id(
            provider_id,
            provider_info,
            auth_manager,
        ))
    }
}

pub fn create_model_provider_for_configured_id_with_account(
    provider_id: String,
    provider_info: ModelProviderInfo,
    auth_manager: Option<Arc<AuthManager>>,
    account_id: String,
    kind: OpenAiAccountKind,
) -> SharedModelProvider {
    if provider_info.is_amazon_bedrock() {
        Arc::new(AccountSelectionErrorProvider {
            info: provider_info,
            auth_manager,
        })
    } else if provider_info.is_native_anthropic() {
        Arc::new(AnthropicModelProvider::new_for_configured_id_with_account(
            provider_id,
            provider_info,
            auth_manager,
            account_id,
            kind,
        ))
    } else {
        Arc::new(ConfiguredModelProvider::new_for_configured_id_with_account(
            provider_id,
            provider_info,
            auth_manager,
            account_id,
            kind,
        ))
    }
}

#[derive(Debug)]
struct AccountSelectionErrorProvider {
    info: ModelProviderInfo,
    auth_manager: Option<Arc<AuthManager>>,
}

impl ModelProvider for AccountSelectionErrorProvider {
    fn info(&self) -> &ModelProviderInfo {
        &self.info
    }

    fn auth_manager(&self) -> Option<Arc<AuthManager>> {
        self.auth_manager.clone()
    }

    fn auth(&self) -> ModelProviderFuture<'_, Option<XkodrAuth>> {
        Box::pin(async { None })
    }

    fn account_state(&self) -> ProviderAccountResult {
        Ok(ProviderAccountState {
            account: None,
            requires_openai_auth: false,
        })
    }

    fn api_auth(
        &self,
    ) -> ModelProviderFuture<'_, xkodr_protocol::error::Result<SharedAuthProvider>> {
        Box::pin(async {
            Err(XkodrErr::UnsupportedOperation(
                "session account selection is not supported for Bedrock".to_string(),
            ))
        })
    }

    fn models_manager(
        &self,
        _xkodr_home: PathBuf,
        config_model_catalog: Option<ModelsResponse>,
    ) -> SharedModelsManager {
        let model_catalog = config_model_catalog
            .or_else(|| xkodr_models_manager::bundled_models_response().ok())
            .unwrap_or_default();
        Arc::new(StaticModelsManager::new(self.auth_manager(), model_catalog))
    }
}

/// Reports whether a configured provider currently has usable runtime credentials.
pub fn configured_provider_has_credentials(
    provider_id: &str,
    provider_info: &ModelProviderInfo,
    auth_manager: &Arc<AuthManager>,
) -> xkodr_protocol::error::Result<bool> {
    let api_key_source =
        ProviderApiKeySource::new(Some(provider_id.to_string()), Some(auth_manager));
    if api_key_source.resolve(provider_info)?.is_some() {
        return Ok(true);
    }
    if provider_info.is_native_anthropic() {
        return crate::anthropic::has_oauth_credentials(auth_manager);
    }
    Ok(false)
}

/// Runtime model provider backed by configured `ModelProviderInfo`.
#[derive(Clone, Debug)]
pub(crate) struct ConfiguredModelProvider {
    info: ModelProviderInfo,
    provider_id: Option<String>,
    auth_manager: Option<Arc<AuthManager>>,
    api_key_source: ProviderApiKeySource,
    account_override: Option<(String, OpenAiAccountKind)>,
}

impl ConfiguredModelProvider {
    pub(crate) fn new(
        provider_info: ModelProviderInfo,
        auth_manager: Option<Arc<AuthManager>>,
    ) -> Self {
        Self::new_with_provider_id(/*provider_id*/ None, provider_info, auth_manager)
    }

    pub(crate) fn new_for_configured_id(
        provider_id: String,
        provider_info: ModelProviderInfo,
        auth_manager: Option<Arc<AuthManager>>,
    ) -> Self {
        Self::new_with_provider_id(Some(provider_id), provider_info, auth_manager)
    }

    fn new_with_provider_id(
        provider_id: Option<String>,
        provider_info: ModelProviderInfo,
        auth_manager: Option<Arc<AuthManager>>,
    ) -> Self {
        let api_key_source = ProviderApiKeySource::new(provider_id.clone(), auth_manager.as_ref());
        let auth_manager = auth_manager_for_provider(auth_manager, &provider_info);
        Self {
            info: provider_info,
            provider_id,
            auth_manager,
            api_key_source,
            account_override: None,
        }
    }

    pub(crate) fn new_for_configured_id_with_account(
        provider_id: String,
        provider_info: ModelProviderInfo,
        auth_manager: Option<Arc<AuthManager>>,
        account_id: String,
        kind: OpenAiAccountKind,
    ) -> Self {
        let mut provider = Self::new_for_configured_id(provider_id, provider_info, auth_manager);
        if kind == OpenAiAccountKind::ApiKey {
            provider.api_key_source = provider.api_key_source.for_account(account_id.clone());
        }
        provider.account_override = Some((account_id, kind));
        provider
    }

    pub(crate) fn provider_api_key(&self) -> xkodr_protocol::error::Result<Option<String>> {
        self.api_key_source.resolve(&self.info)
    }

    fn required_provider_api_key(&self) -> xkodr_protocol::error::Result<Option<String>> {
        match self.provider_api_key()? {
            Some(api_key) => Ok(Some(api_key)),
            None => self.info.api_key(),
        }
    }

    async fn selected_openai_auth(
        &self,
    ) -> xkodr_protocol::error::Result<Option<(Arc<AuthManager>, XkodrAuth)>> {
        let Some((account_id, kind)) = &self.account_override else {
            return Ok(None);
        };
        if self.provider_id.as_deref() != Some(OPENAI_PROVIDER_ID) {
            return Ok(None);
        }
        let auth_manager = self.auth_manager.as_ref().ok_or_else(|| {
            XkodrErr::Io(std::io::Error::other("account auth manager is unavailable"))
        })?;
        let scoped_auth_manager = auth_manager
            .auth_manager_for_named_account(account_id, kind.clone())
            .await
            .map_err(XkodrErr::Io)?;
        let auth = scoped_auth_manager
            .auth()
            .await
            .ok_or_else(|| XkodrErr::Io(std::io::Error::other("selected account has no auth")))?;
        Ok(Some((scoped_auth_manager, auth)))
    }
}

impl ModelProvider for ConfiguredModelProvider {
    fn info(&self) -> &ModelProviderInfo {
        &self.info
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            namespace_tools: self.info.namespace_tools,
            ..ProviderCapabilities::default()
        }
    }

    fn auth_manager(&self) -> Option<Arc<AuthManager>> {
        self.auth_manager.clone()
    }

    fn auth(&self) -> ModelProviderFuture<'_, Option<XkodrAuth>> {
        Box::pin(async move {
            if self.provider_id.as_deref() == Some(OPENAI_PROVIDER_ID)
                && self.account_override.is_some()
            {
                return self
                    .selected_openai_auth()
                    .await
                    .ok()
                    .flatten()
                    .map(|(_, auth)| auth);
            }
            match self.auth_manager.as_ref() {
                Some(auth_manager) => auth_manager.auth().await,
                None => None,
            }
        })
    }

    fn api_provider(&self) -> ModelProviderFuture<'_, xkodr_protocol::error::Result<Provider>> {
        Box::pin(async move {
            if self.account_override.is_some()
                && self.provider_id.as_deref() == Some(OPENAI_PROVIDER_ID)
            {
                let (_, auth) = self.selected_openai_auth().await?.ok_or_else(|| {
                    XkodrErr::Io(std::io::Error::other("selected account missing"))
                })?;
                let mut provider = self.info().clone();
                provider.env_key = None;
                provider.experimental_bearer_token = None;
                provider.auth = None;
                return provider.to_api_provider(Some(auth.auth_mode()));
            }
            if let Some((_, OpenAiAccountKind::ApiKey)) = &self.account_override {
                self.required_provider_api_key()?;
                let mut provider = self.info().clone();
                provider.env_key = None;
                provider.experimental_bearer_token = None;
                provider.auth = None;
                return provider.to_api_provider(Some(xkodr_protocol::auth::AuthMode::ApiKey));
            }
            let auth = self.auth().await;
            self.info()
                .to_api_provider(auth.as_ref().map(XkodrAuth::auth_mode))
        })
    }

    fn api_auth(
        &self,
    ) -> ModelProviderFuture<'_, xkodr_protocol::error::Result<SharedAuthProvider>> {
        Box::pin(async move {
            if self.provider_id.as_deref() == Some(OPENAI_PROVIDER_ID)
                && self.account_override.is_some()
            {
                let (_, auth) = self.selected_openai_auth().await?.ok_or_else(|| {
                    XkodrErr::Io(std::io::Error::other("selected account missing"))
                })?;
                let mut provider = self.info().clone();
                provider.env_key = None;
                provider.experimental_bearer_token = None;
                provider.auth = None;
                return resolve_provider_auth(Some(&auth), &provider);
            }
            let auth = self.auth().await;
            let api_key = self.required_provider_api_key()?;
            resolve_provider_auth_with_api_key(auth.as_ref(), self.info(), api_key)
        })
    }

    fn api_auth_for_scope(
        &self,
        scope: ProviderAuthScope,
    ) -> ModelProviderFuture<'_, xkodr_protocol::error::Result<ResolvedProviderAuth>> {
        Box::pin(async move {
            if self.provider_id.as_deref() == Some(OPENAI_PROVIDER_ID)
                && self.account_override.is_some()
            {
                let (auth_manager, auth) = self.selected_openai_auth().await?.ok_or_else(|| {
                    XkodrErr::Io(std::io::Error::other("selected account missing"))
                })?;
                let mut provider = self.info().clone();
                provider.env_key = None;
                provider.experimental_bearer_token = None;
                provider.auth = None;
                return resolve_provider_auth_for_scope(
                    Some(auth_manager),
                    Some(&auth),
                    &provider,
                    scope,
                )
                .await;
            }
            if self.account_override.is_some() || !provider_uses_first_party_auth_path(self.info())
            {
                return self.api_auth().await.map(ResolvedProviderAuth::new);
            }
            let auth = self.auth().await;
            resolve_provider_auth_for_scope(self.auth_manager(), auth.as_ref(), self.info(), scope)
                .await
        })
    }

    fn account_state(&self) -> ProviderAccountResult {
        if let Some((_, kind)) = &self.account_override
            && self.provider_id.as_deref() == Some(OPENAI_PROVIDER_ID)
        {
            return Ok(ProviderAccountState {
                account: matches!(kind, OpenAiAccountKind::ApiKey)
                    .then_some(ProviderAccount::ApiKey),
                requires_openai_auth: self.info.requires_openai_auth,
            });
        }
        let account = if self.info.requires_openai_auth {
            self.auth_manager
                .as_ref()
                .and_then(|auth_manager| {
                    let auth = auth_manager.auth_cached()?;
                    if auth_manager.refresh_failure_for_auth(&auth).is_some() {
                        return None;
                    }
                    if matches!(auth, XkodrAuth::Headers(_)) {
                        return None;
                    }
                    Some(auth)
                })
                .map(|auth| match &auth {
                    XkodrAuth::ApiKey(_) => Ok(ProviderAccount::ApiKey),
                    XkodrAuth::BedrockApiKey(_) => {
                        Err(ProviderAccountError::UnsupportedBedrockApiKeyAuth)
                    }
                    XkodrAuth::Chatgpt(_)
                    | XkodrAuth::ChatgptAuthTokens(_)
                    | XkodrAuth::Headers(_)
                    | XkodrAuth::AgentIdentity(_)
                    | XkodrAuth::PersonalAccessToken(_) => {
                        let email = auth.get_account_email();
                        let plan_type = auth.account_plan_type();

                        plan_type
                            .map(|plan_type| ProviderAccount::Chatgpt { email, plan_type })
                            .ok_or(ProviderAccountError::MissingChatgptAccountDetails)
                    }
                })
                .transpose()?
        } else {
            None
        };

        Ok(ProviderAccountState {
            account,
            requires_openai_auth: self.info.requires_openai_auth,
        })
    }

    fn models_manager(
        &self,
        xkodr_home: PathBuf,
        config_model_catalog: Option<ModelsResponse>,
    ) -> SharedModelsManager {
        match config_model_catalog {
            Some(model_catalog) => Arc::new(StaticModelsManager::new(
                self.auth_manager.clone(),
                model_catalog,
            )),
            None => {
                let endpoint = self.models_endpoint();
                Arc::new(OpenAiModelsManager::new(
                    xkodr_home,
                    endpoint,
                    self.auth_manager.clone(),
                ))
            }
        }
    }

    fn models_manager_without_cache(
        &self,
        config_model_catalog: Option<ModelsResponse>,
    ) -> SharedModelsManager {
        match config_model_catalog {
            Some(model_catalog) => Arc::new(StaticModelsManager::new(
                self.auth_manager.clone(),
                model_catalog,
            )),
            None => {
                let endpoint = self.models_endpoint();
                Arc::new(OpenAiModelsManager::new_without_cache(
                    endpoint,
                    self.auth_manager.clone(),
                ))
            }
        }
    }
}

impl ConfiguredModelProvider {
    pub(super) fn models_endpoint(&self) -> Arc<dyn ModelsEndpointClient> {
        if self.info.is_native_deepseek() {
            return Arc::new(DeepSeekModelsEndpoint::new_with_api_key_source(
                self.info.clone(),
                self.auth_manager.clone(),
                Some(self.api_key_source.clone()),
            ));
        }
        match self.info.wire_api {
            WireApi::Gemini => Arc::new(GeminiModelsEndpoint::new_with_api_key_source(
                self.info.clone(),
                self.auth_manager.clone(),
                Some(self.api_key_source.clone()),
            )),
            WireApi::Anthropic | WireApi::Responses => {
                Arc::new(OpenAiModelsEndpoint::new_with_api_key_source(
                    self.info.clone(),
                    self.auth_manager.clone(),
                    Some(self.api_key_source.clone()),
                    /*api_auth_override*/ None,
                ))
            }
        }
    }
}

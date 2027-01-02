use std::fmt;
use std::io;
use std::sync::Arc;

use xkodr_login::AuthManager;
use xkodr_login::ProviderCredentialStore;
use xkodr_model_provider_info::ModelProviderInfo;
use xkodr_protocol::error::Result;

#[derive(Clone)]
pub(crate) struct ProviderApiKeySource {
    provider_id: Option<String>,
    credential_store: Option<ProviderCredentialStore>,
    account_name: Option<String>,
    fixed_api_key: Option<Option<String>>,
}

impl fmt::Debug for ProviderApiKeySource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProviderApiKeySource")
            .field("provider_id", &self.provider_id)
            .field(
                "credential_store_configured",
                &self.credential_store.is_some(),
            )
            .field("account_name", &self.account_name)
            .field("fixed_api_key_configured", &self.fixed_api_key.is_some())
            .finish()
    }
}

impl ProviderApiKeySource {
    pub(crate) fn new(
        provider_id: Option<String>,
        auth_manager: Option<&Arc<AuthManager>>,
    ) -> Self {
        let credential_store = auth_manager.map(|auth_manager| auth_manager.provider_credentials());
        Self {
            provider_id,
            credential_store,
            account_name: None,
            fixed_api_key: None,
        }
    }

    pub(crate) fn for_account(mut self, account_name: String) -> Self {
        self.account_name = Some(account_name);
        self
    }

    pub(crate) fn resolve(&self, provider: &ModelProviderInfo) -> Result<Option<String>> {
        if let Some(api_key) = &self.fixed_api_key {
            return Ok(api_key.clone());
        }
        if let Some(account_name) = &self.account_name {
            let (Some(provider_id), Some(credential_store)) =
                (&self.provider_id, &self.credential_store)
            else {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "provider account is unavailable",
                )
                .into());
            };
            return credential_store
                .named_api_key(provider_id, account_name)?
                .map(Some)
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::NotFound, "provider account not found").into()
                });
        }
        if let (Some(provider_id), Some(credential_store)) =
            (&self.provider_id, &self.credential_store)
            && let Some(api_key) = credential_store.selected_api_key(provider_id)?
        {
            return Ok(Some(api_key));
        }
        if let Some(env_key) = &provider.env_key
            && let Some(api_key) = std::env::var(env_key)
                .ok()
                .filter(|value| !value.trim().is_empty())
        {
            return Ok(Some(api_key));
        }
        let (Some(provider_id), Some(credential_store)) =
            (&self.provider_id, &self.credential_store)
        else {
            return Ok(None);
        };
        credential_store.api_key(provider_id).map_err(Into::into)
    }
}

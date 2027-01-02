use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;

use serde::Deserialize;
use serde::Serialize;
use xkodr_secrets::SecretName;
use xkodr_secrets::SecretScope;
use xkodr_secrets::SecretsBackendKind;
use xkodr_secrets::SecretsManager;

const PROVIDER_CREDENTIALS_SCHEMA_VERSION: u32 = 1;
const PROVIDER_CREDENTIALS_SECRET: &str = "XKODR_MODEL_PROVIDER_CREDENTIALS";
const DEEPGRAM_VOICE_PROVIDER: &str = "__xkodr_deepgram_voice";

static CREDENTIAL_WRITE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone)]
pub struct ProviderCredentialStore {
    xkodr_home: PathBuf,
    secrets: SecretsManager,
    cached_credentials: Arc<Mutex<Option<(Option<Vec<u8>>, ProviderCredentials)>>>,
}

impl fmt::Debug for ProviderCredentialStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProviderCredentialStore")
            .field("xkodr_home", &self.xkodr_home)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Default, Deserialize, Serialize)]
struct ProviderCredentials {
    schema_version: u32,
    api_keys: BTreeMap<String, String>,
    #[serde(default)]
    named_api_keys: BTreeMap<String, BTreeMap<String, String>>,
    #[serde(default)]
    active_api_keys: BTreeMap<String, String>,
    #[serde(default)]
    deepgram_voice_api_key: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderAccount {
    pub name: String,
    pub active: bool,
}

enum AccountWriteMode {
    Add,
    Replace,
}

impl ProviderCredentialStore {
    pub fn new(xkodr_home: PathBuf) -> Self {
        Self {
            secrets: SecretsManager::new(xkodr_home.clone(), SecretsBackendKind::Local),
            xkodr_home,
            cached_credentials: Arc::new(Mutex::new(None)),
        }
    }

    #[doc(hidden)]
    pub fn new_with_keyring_store(
        xkodr_home: PathBuf,
        keyring_store: std::sync::Arc<dyn xkodr_keyring_store::KeyringStore>,
    ) -> Self {
        Self {
            secrets: SecretsManager::new_with_keyring_store(
                xkodr_home.clone(),
                SecretsBackendKind::Local,
                keyring_store,
            ),
            xkodr_home,
            cached_credentials: Arc::new(Mutex::new(None)),
        }
    }

    pub fn api_key(&self, provider_id: &str) -> std::io::Result<Option<String>> {
        validate_provider_id(provider_id)?;
        Ok(self.load()?.api_keys.get(provider_id).cloned())
    }

    pub fn selected_api_key(&self, provider_id: &str) -> std::io::Result<Option<String>> {
        validate_provider_id(provider_id)?;
        let credentials = self.load()?;
        Ok(credentials
            .active_api_keys
            .get(provider_id)
            .and_then(|_| credentials.api_keys.get(provider_id))
            .cloned())
    }

    pub fn named_api_key(&self, provider_id: &str, name: &str) -> std::io::Result<Option<String>> {
        validate_provider_id(provider_id)?;
        let credentials = self.load()?;
        Ok(credentials
            .named_api_keys
            .get(provider_id)
            .and_then(|keys| keys.get(name))
            .or_else(|| {
                (name == "Default")
                    .then(|| credentials.api_keys.get(provider_id))
                    .flatten()
            })
            .cloned())
    }

    pub fn has_api_key(&self, provider_id: &str) -> std::io::Result<bool> {
        self.api_key(provider_id).map(|api_key| api_key.is_some())
    }

    pub fn deepgram_voice_api_key(&self) -> std::io::Result<Option<String>> {
        self.api_key(DEEPGRAM_VOICE_PROVIDER)
    }

    pub fn has_deepgram_voice_api_key(&self) -> std::io::Result<bool> {
        self.has_api_key(DEEPGRAM_VOICE_PROVIDER)
    }

    pub fn set_deepgram_voice_api_key(&self, api_key: &str) -> std::io::Result<()> {
        self.set_api_key(DEEPGRAM_VOICE_PROVIDER, api_key)
    }

    pub fn delete_deepgram_voice_api_key(&self) -> std::io::Result<bool> {
        self.delete_api_key(DEEPGRAM_VOICE_PROVIDER)
    }

    pub fn list_deepgram_accounts(&self) -> std::io::Result<Vec<ProviderAccount>> {
        self.list_api_key_accounts(DEEPGRAM_VOICE_PROVIDER)
    }

    pub fn set_named_deepgram_api_key(&self, name: &str, api_key: &str) -> std::io::Result<()> {
        self.set_named_api_key(DEEPGRAM_VOICE_PROVIDER, name, api_key)
    }

    pub fn switch_deepgram_account(&self, name: &str) -> std::io::Result<()> {
        self.switch_api_key_account(DEEPGRAM_VOICE_PROVIDER, name)
    }

    pub fn delete_named_deepgram_api_key(&self, name: &str) -> std::io::Result<bool> {
        self.delete_named_api_key(DEEPGRAM_VOICE_PROVIDER, name)
    }

    pub fn set_api_key(&self, provider_id: &str, api_key: &str) -> std::io::Result<()> {
        self.write_named_api_key(provider_id, "Default", api_key, AccountWriteMode::Replace)
    }

    pub fn delete_api_key(&self, provider_id: &str) -> std::io::Result<bool> {
        let active = self
            .list_api_key_accounts(provider_id)?
            .into_iter()
            .find(|account| account.active);
        match active {
            Some(account) => self.delete_named_api_key(provider_id, &account.name),
            None => Ok(false),
        }
    }

    pub fn list_api_key_accounts(
        &self,
        provider_id: &str,
    ) -> std::io::Result<Vec<ProviderAccount>> {
        validate_provider_id(provider_id)?;
        let credentials = self.load()?;
        let active = credentials
            .active_api_keys
            .get(provider_id)
            .map(String::as_str)
            .or_else(|| {
                credentials
                    .api_keys
                    .contains_key(provider_id)
                    .then_some("Default")
            });
        let mut names: Vec<String> = credentials
            .named_api_keys
            .get(provider_id)
            .map(|keys| keys.keys().cloned().collect())
            .unwrap_or_default();
        if credentials.api_keys.contains_key(provider_id)
            && !names.iter().any(|name| name == "Default")
            && !credentials.active_api_keys.contains_key(provider_id)
        {
            names.push("Default".to_string());
        }
        Ok(names
            .into_iter()
            .map(|name| ProviderAccount {
                active: Some(name.as_str()) == active,
                name,
            })
            .collect())
    }

    pub fn set_named_api_key(
        &self,
        provider_id: &str,
        name: &str,
        api_key: &str,
    ) -> std::io::Result<()> {
        self.write_named_api_key(provider_id, name, api_key, AccountWriteMode::Add)
    }

    fn write_named_api_key(
        &self,
        provider_id: &str,
        name: &str,
        api_key: &str,
        mode: AccountWriteMode,
    ) -> std::io::Result<()> {
        validate_provider_id(provider_id)?;
        let name = name.trim();
        let api_key = api_key.trim();
        if name.is_empty() || name.len() > 128 || api_key.is_empty() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "account name must be nonempty and at most 128 bytes, and API key must not be empty",
            ));
        }
        let _guard = CREDENTIAL_WRITE_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _file_lock = self.lock_credentials()?;
        let mut credentials = self.load_from_storage()?;
        let selected_name = if matches!(mode, AccountWriteMode::Replace) {
            credentials
                .active_api_keys
                .get(provider_id)
                .cloned()
                .unwrap_or_else(|| name.to_string())
        } else {
            name.to_string()
        };
        let name = selected_name.as_str();
        if provider_id == DEEPGRAM_VOICE_PROVIDER {
            credentials.deepgram_voice_api_key = None;
        }
        if matches!(mode, AccountWriteMode::Add)
            && (credentials
                .named_api_keys
                .get(provider_id)
                .is_some_and(|keys| keys.contains_key(name))
                || (name == "Default"
                    && !credentials.active_api_keys.contains_key(provider_id)
                    && credentials.api_keys.contains_key(provider_id)))
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "account already exists",
            ));
        }
        if !credentials.active_api_keys.contains_key(provider_id)
            && let Some(existing) = credentials.api_keys.get(provider_id)
        {
            credentials
                .named_api_keys
                .entry(provider_id.to_string())
                .or_default()
                .insert("Default".to_string(), existing.clone());
        }
        credentials
            .named_api_keys
            .entry(provider_id.to_string())
            .or_default()
            .insert(name.to_string(), api_key.to_string());
        credentials
            .active_api_keys
            .insert(provider_id.to_string(), name.to_string());
        credentials
            .api_keys
            .insert(provider_id.to_string(), api_key.to_string());
        self.save(&credentials)
    }

    pub fn switch_api_key_account(&self, provider_id: &str, name: &str) -> std::io::Result<()> {
        validate_provider_id(provider_id)?;
        let _guard = CREDENTIAL_WRITE_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _file_lock = self.lock_credentials()?;
        let mut credentials = self.load_from_storage()?;
        let key = credentials
            .named_api_keys
            .get(provider_id)
            .and_then(|keys| keys.get(name))
            .cloned()
            .or_else(|| {
                if name == "Default" && !credentials.active_api_keys.contains_key(provider_id) {
                    credentials.api_keys.get(provider_id).cloned()
                } else {
                    None
                }
            })
            .ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::NotFound, "account not found")
            })?;
        credentials.api_keys.insert(provider_id.to_string(), key);
        if credentials.named_api_keys.contains_key(provider_id) {
            credentials
                .active_api_keys
                .insert(provider_id.to_string(), name.to_string());
        }
        self.save(&credentials)
    }

    pub fn delete_named_api_key(&self, provider_id: &str, name: &str) -> std::io::Result<bool> {
        validate_provider_id(provider_id)?;
        let _guard = CREDENTIAL_WRITE_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _file_lock = self.lock_credentials()?;
        let mut credentials = self.load_from_storage()?;
        if provider_id == DEEPGRAM_VOICE_PROVIDER {
            credentials.deepgram_voice_api_key = None;
        }
        if !credentials.active_api_keys.contains_key(provider_id)
            && !credentials.named_api_keys.contains_key(provider_id)
            && name == "Default"
        {
            let removed = credentials.api_keys.remove(provider_id).is_some();
            if removed {
                self.save(&credentials)?;
            }
            return Ok(removed);
        }
        let removed = credentials
            .named_api_keys
            .get_mut(provider_id)
            .is_some_and(|keys| keys.remove(name).is_some());
        if removed {
            if credentials
                .named_api_keys
                .get(provider_id)
                .is_some_and(BTreeMap::is_empty)
            {
                credentials.named_api_keys.remove(provider_id);
            }
            if credentials
                .active_api_keys
                .get(provider_id)
                .is_some_and(|active| active == name)
            {
                credentials.active_api_keys.remove(provider_id);
                credentials.api_keys.remove(provider_id);
            }
            self.save(&credentials)?;
        }
        Ok(removed)
    }

    fn lock_credentials(&self) -> std::io::Result<std::fs::File> {
        std::fs::create_dir_all(&self.xkodr_home)?;
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.xkodr_home.join("provider-credentials.lock"))?;
        file.lock()?;
        Ok(file)
    }

    fn load(&self) -> std::io::Result<ProviderCredentials> {
        let path = self.xkodr_home.join("secrets").join("local.age");
        let read_ciphertext = || match std::fs::read(&path) {
            Ok(data) => Ok(Some(data)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        };
        let mut cache = self
            .cached_credentials
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            let before = read_ciphertext()?;
            if let Some((ciphertext, credentials)) = cache.as_ref()
                && *ciphertext == before
            {
                return Ok(credentials.clone());
            }
            let credentials = self.load_from_storage()?;
            if read_ciphertext()? == before {
                *cache = Some((before, credentials.clone()));
                return Ok(credentials);
            }
        }
    }

    fn load_from_storage(&self) -> std::io::Result<ProviderCredentials> {
        let secret_name = credential_secret_name()?;
        let Some(serialized) = self
            .secrets
            .get(&SecretScope::Global, &secret_name)
            .map_err(provider_credentials_error)?
        else {
            let credentials = ProviderCredentials {
                schema_version: PROVIDER_CREDENTIALS_SCHEMA_VERSION,
                api_keys: BTreeMap::new(),
                named_api_keys: BTreeMap::new(),
                active_api_keys: BTreeMap::new(),
                deepgram_voice_api_key: None,
            };
            return Ok(credentials);
        };
        let mut credentials: ProviderCredentials =
            serde_json::from_str(&serialized).map_err(provider_credentials_error)?;
        if let Some(key) = &credentials.deepgram_voice_api_key {
            credentials
                .api_keys
                .entry(DEEPGRAM_VOICE_PROVIDER.to_string())
                .or_insert_with(|| key.clone());
        }
        if credentials.schema_version != PROVIDER_CREDENTIALS_SCHEMA_VERSION {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "unsupported provider credential schema {}; expected {PROVIDER_CREDENTIALS_SCHEMA_VERSION}",
                    credentials.schema_version
                ),
            ));
        }
        Ok(credentials)
    }

    fn save(&self, credentials: &ProviderCredentials) -> std::io::Result<()> {
        let secret_name = credential_secret_name()?;
        if credentials.api_keys.is_empty()
            && credentials.named_api_keys.is_empty()
            && credentials.deepgram_voice_api_key.is_none()
        {
            self.secrets
                .delete(&SecretScope::Global, &secret_name)
                .map_err(provider_credentials_error)?;
            return Ok(());
        }
        let serialized = serde_json::to_string(credentials).map_err(provider_credentials_error)?;
        self.secrets
            .set(&SecretScope::Global, &secret_name, &serialized)
            .map_err(provider_credentials_error)
    }
}

fn credential_secret_name() -> std::io::Result<SecretName> {
    SecretName::new(PROVIDER_CREDENTIALS_SECRET).map_err(provider_credentials_error)
}

fn validate_provider_id(provider_id: &str) -> std::io::Result<()> {
    if provider_id.trim().is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "provider ID must not be empty",
        ));
    }
    Ok(())
}

fn provider_credentials_error(error: impl fmt::Display) -> std::io::Error {
    std::io::Error::other(format!("provider credential storage failed: {error}"))
}

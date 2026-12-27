use std::collections::BTreeMap;
use std::collections::HashSet;
use std::fs;
use std::fs::OpenOptions;
use std::io;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;
use std::time::Instant;

use serde::Deserialize;
use serde::Serialize;
use sha2::Digest;
use sha2::Sha256;
use std::fmt;
use tokio::sync::Mutex as AsyncMutex;
use xkodr_utils_path::write_atomically;

const STICKY_ACCOUNT_DURATION: Duration = Duration::from_secs(20 * 60);

#[derive(Clone, PartialEq, Eq)]
pub struct AnthropicOAuthCredential {
    pub access_token: String,
    pub refresh_token: String,
    pub email: String,
    pub expires_at: String,
    pub account_id: String,
    pub last_refresh_at: Option<String>,
}

impl fmt::Debug for AnthropicOAuthCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AnthropicOAuthCredential")
            .field("access_token", &"<redacted>")
            .field("refresh_token", &"<redacted>")
            .field("email", &"<redacted>")
            .field("expires_at", &self.expires_at)
            .field("account_id", &"<redacted>")
            .field("last_refresh_at", &self.last_refresh_at)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct AnthropicOAuthAccount {
    pub credential: AnthropicOAuthCredential,
    pub source_path: PathBuf,
}

impl fmt::Debug for AnthropicOAuthAccount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AnthropicOAuthAccount")
            .field("credential", &self.credential)
            .field("source_path", &"<redacted>")
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnthropicCredentialLoad {
    pub accounts: Vec<AnthropicOAuthAccount>,
    pub failures: Vec<AnthropicCredentialLoadFailure>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct AnthropicCredentialLoadFailure {
    pub path: PathBuf,
    pub message: String,
}

impl fmt::Debug for AnthropicCredentialLoadFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AnthropicCredentialLoadFailure")
            .field("path", &"<redacted>")
            .field("message", &self.message)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnthropicOAuthAccountInfo {
    pub id: String,
    pub name: String,
    pub active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnthropicAccountFailureKind {
    RateLimit,
    Auth,
    Forbidden,
    Server,
    Network,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnthropicAccountUnavailable {
    pub failure_kind: Option<AnthropicAccountFailureKind>,
    pub retry_after: Option<Duration>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnthropicAccountPoolError {
    DuplicateAccount,
    SelectedAccountMissing,
}

impl fmt::Display for AnthropicAccountPoolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateAccount => f.write_str("duplicate Anthropic OAuth account"),
            Self::SelectedAccountMissing => {
                f.write_str("selected Anthropic OAuth account is missing")
            }
        }
    }
}

impl std::error::Error for AnthropicAccountPoolError {}

pub struct AnthropicAccountPool {
    state: Mutex<PoolState>,
}

impl fmt::Debug for AnthropicAccountPool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        f.debug_struct("AnthropicAccountPool")
            .field("account_count", &state.accounts.len())
            .finish()
    }
}

struct PoolState {
    accounts: Vec<AccountState>,
    current_index: Option<usize>,
    sticky_until: Instant,
    selected_path: Option<PathBuf>,
}

struct AccountState {
    account: AnthropicOAuthAccount,
    refresh_lock: Arc<AsyncMutex<()>>,
    cooldown_until: Instant,
    failure_count: u32,
    last_failure_kind: Option<AnthropicAccountFailureKind>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct StoredAnthropicOAuthCredential {
    access_token: String,
    refresh_token: String,
    email: String,
    #[serde(alias = "expired")]
    expires_at: String,
    #[serde(default, alias = "account_uuid")]
    account_id: String,
    #[serde(default, alias = "last_refresh")]
    last_refresh_at: Option<String>,
    #[serde(default, rename = "type")]
    credential_type: Option<String>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct AnthropicOAuthAccountSettings {
    #[serde(default)]
    selected_account: Option<String>,
    #[serde(default)]
    selection_explicit: bool,
    #[serde(default)]
    selection_generation: u64,
    #[serde(default)]
    account_names: BTreeMap<String, String>,
}

const ANTHROPIC_ACCOUNT_SETTINGS_FILE: &str = ".anthropic-account-settings.json";
const ANTHROPIC_ACCOUNT_SETTINGS_LOCK_FILE: &str = ".anthropic-account-settings.lock";

impl AnthropicAccountPool {
    pub fn new(accounts: Vec<AnthropicOAuthAccount>) -> Result<Self, AnthropicAccountPoolError> {
        Self::new_with_selected_path(accounts, None)
    }

    pub fn new_with_selected_path(
        accounts: Vec<AnthropicOAuthAccount>,
        selected_path: Option<PathBuf>,
    ) -> Result<Self, AnthropicAccountPoolError> {
        let mut emails = HashSet::new();
        for account in &accounts {
            if !emails.insert(account.credential.email.clone()) {
                return Err(AnthropicAccountPoolError::DuplicateAccount);
            }
        }
        if selected_path.as_ref().is_some_and(|selected_path| {
            !accounts
                .iter()
                .any(|account| &account.source_path == selected_path)
        }) {
            return Err(AnthropicAccountPoolError::SelectedAccountMissing);
        }

        let now = Instant::now();
        Ok(Self {
            state: Mutex::new(PoolState {
                accounts: accounts
                    .into_iter()
                    .map(|account| AccountState {
                        account,
                        refresh_lock: Arc::new(AsyncMutex::new(())),
                        cooldown_until: now,
                        failure_count: 0,
                        last_failure_kind: None,
                    })
                    .collect(),
                current_index: None,
                sticky_until: now,
                selected_path,
            }),
        })
    }

    pub fn account_count(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .accounts
            .len()
    }

    pub fn select(&self) -> Result<AnthropicOAuthAccount, AnthropicAccountUnavailable> {
        let now = Instant::now();
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        if let Some(selected_path) = state.selected_path.as_ref() {
            let Some(account) = state
                .accounts
                .iter()
                .find(|account| &account.account.source_path == selected_path)
            else {
                return Err(unavailable_account(&state, now));
            };
            if account.cooldown_until <= now {
                return Ok(account.account.clone());
            }
            return Err(unavailable_account(&state, now));
        }

        if let Some(index) = state.current_index
            && now < state.sticky_until
            && state.accounts[index].cooldown_until <= now
        {
            return Ok(state.accounts[index].account.clone());
        }

        let count = state.accounts.len();
        let start = state
            .current_index
            .map_or(0, |index| (index + 1) % count.max(1));
        for offset in 0..count {
            let index = (start + offset) % count;
            if state.accounts[index].cooldown_until <= now {
                state.current_index = Some(index);
                state.sticky_until = now + STICKY_ACCOUNT_DURATION;
                return Ok(state.accounts[index].account.clone());
            }
        }

        Err(unavailable_account(&state, now))
    }

    pub fn record_failure(&self, source_path: &Path, kind: AnthropicAccountFailureKind) -> bool {
        let now = Instant::now();
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(index) = state
            .accounts
            .iter()
            .position(|account| account.account.source_path == source_path)
        else {
            return false;
        };

        let account = &mut state.accounts[index];
        account.failure_count = account.failure_count.saturating_add(1);
        account.last_failure_kind = Some(kind);
        account.cooldown_until = now + failure_backoff(kind, account.failure_count);
        if state.current_index == Some(index) {
            state.sticky_until = now;
        }
        true
    }

    pub fn record_success(&self, source_path: &Path) -> bool {
        let now = Instant::now();
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(account) = state
            .accounts
            .iter_mut()
            .find(|account| account.account.source_path == source_path)
        else {
            return false;
        };

        account.cooldown_until = now;
        account.failure_count = 0;
        account.last_failure_kind = None;
        true
    }

    pub fn credential(&self, source_path: &Path) -> Option<AnthropicOAuthCredential> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .accounts
            .iter()
            .find(|account| account.account.source_path == source_path)
            .map(|account| account.account.credential.clone())
    }

    pub fn update_credential(
        &self,
        source_path: &Path,
        credential: AnthropicOAuthCredential,
    ) -> bool {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(account) = state
            .accounts
            .iter_mut()
            .find(|account| account.account.source_path == source_path)
        else {
            return false;
        };
        account.account.credential = credential;
        true
    }

    pub fn refresh_lock(&self, source_path: &Path) -> Option<Arc<AsyncMutex<()>>> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .accounts
            .iter()
            .find(|account| account.account.source_path == source_path)
            .map(|account| Arc::clone(&account.refresh_lock))
    }

    pub fn has_available_account(&self) -> bool {
        let now = Instant::now();
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match state.selected_path.as_ref() {
            Some(selected_path) => state.accounts.iter().any(|account| {
                &account.account.source_path == selected_path && account.cooldown_until <= now
            }),
            None => state
                .accounts
                .iter()
                .any(|account| account.cooldown_until <= now),
        }
    }
}

pub fn store_anthropic_oauth_credential_named(
    directory: &Path,
    name: &str,
    credential: &AnthropicOAuthCredential,
) -> io::Result<String> {
    with_account_settings_lock(directory, || {
        store_named_oauth_credential(directory, name, credential, None).map(|(id, _)| id)
    })
}

pub fn store_anthropic_oauth_credential_named_if_generation(
    directory: &Path,
    name: &str,
    credential: &AnthropicOAuthCredential,
    expected_generation: u64,
) -> io::Result<bool> {
    with_account_settings_lock(directory, || {
        store_named_oauth_credential(directory, name, credential, Some(expected_generation))
            .map(|(_, selected)| selected)
    })
}

fn store_named_oauth_credential(
    directory: &Path,
    name: &str,
    credential: &AnthropicOAuthCredential,
    expected_generation: Option<u64>,
) -> io::Result<(String, bool)> {
    let name = name.trim();
    if name.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Anthropic OAuth account name cannot be empty",
        ));
    }
    if name.len() > 128 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Anthropic OAuth account name must be at most 128 bytes",
        ));
    }

    let id = named_account_id(name);
    let path = directory.join(&id);
    let loaded = load_anthropic_oauth_credentials(directory)?;
    if path.exists() {
        match loaded
            .accounts
            .iter()
            .find(|account| account.source_path == path)
        {
            Some(account) if account.credential.email != credential.email => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "an Anthropic OAuth account with this name already exists",
                ));
            }
            Some(_) => {}
            None => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "an Anthropic OAuth credential with this name is invalid",
                ));
            }
        }
    }
    if loaded
        .accounts
        .iter()
        .any(|account| account.credential.email == credential.email && account.source_path != path)
    {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "an Anthropic OAuth account with this email is already stored",
        ));
    }
    let mut settings = load_account_settings(directory)?;
    settings.account_names.insert(id.clone(), name.to_string());
    persist_anthropic_oauth_credential(&path, credential)?;
    let selected =
        expected_generation.is_none_or(|generation| generation == settings.selection_generation);
    if selected {
        settings.selected_account = Some(id.clone());
        settings.selection_explicit = true;
        increment_selection_generation(&mut settings)?;
    }
    persist_account_settings(directory, &settings)?;
    Ok((id, selected))
}

pub fn list_anthropic_oauth_accounts(
    directory: &Path,
) -> io::Result<Vec<AnthropicOAuthAccountInfo>> {
    let loaded = load_anthropic_oauth_credentials(directory)?;
    let settings = load_account_settings(directory)?;
    Ok(loaded
        .accounts
        .into_iter()
        .map(|account| {
            let id = account_id(&account.source_path);
            AnthropicOAuthAccountInfo {
                name: settings
                    .account_names
                    .get(&id)
                    .cloned()
                    .unwrap_or(account.credential.email),
                active: settings.selected_account.as_deref() == Some(&id),
                id,
            }
        })
        .collect())
}

pub fn selected_anthropic_oauth_account(directory: &Path) -> io::Result<Option<String>> {
    Ok(load_account_settings(directory)?.selected_account)
}

pub fn anthropic_oauth_selection_is_explicit(directory: &Path) -> io::Result<bool> {
    Ok(load_account_settings(directory)?.selection_explicit)
}

pub fn anthropic_oauth_selection_generation(directory: &Path) -> io::Result<u64> {
    Ok(load_account_settings(directory)?.selection_generation)
}

pub fn select_anthropic_oauth_account(directory: &Path, id: &str) -> io::Result<()> {
    with_account_settings_lock(directory, || {
        if !load_anthropic_oauth_credentials(directory)?
            .accounts
            .iter()
            .any(|account| account_id(&account.source_path) == id)
        {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "Anthropic OAuth account was not found",
            ));
        }
        let mut settings = load_account_settings(directory)?;
        settings.selected_account = Some(id.to_string());
        settings.selection_explicit = true;
        increment_selection_generation(&mut settings)?;
        persist_account_settings(directory, &settings)
    })
}

pub fn clear_anthropic_oauth_selection(directory: &Path) -> io::Result<()> {
    with_account_settings_lock(directory, || clear_oauth_selection_locked(directory))
}

pub fn with_anthropic_oauth_api_key_switch<T>(
    directory: &Path,
    operation: impl FnOnce() -> io::Result<T>,
) -> io::Result<T> {
    with_account_settings_lock(directory, || {
        let value = operation()?;
        clear_oauth_selection_locked(directory)?;
        Ok(value)
    })
}

fn clear_oauth_selection_locked(directory: &Path) -> io::Result<()> {
    let mut settings = load_account_settings(directory)?;
    settings.selected_account = None;
    settings.selection_explicit = false;
    increment_selection_generation(&mut settings)?;
    persist_account_settings(directory, &settings)
}

pub fn delete_anthropic_oauth_account(directory: &Path, id: &str) -> io::Result<bool> {
    with_account_settings_lock(directory, || {
        let path = directory.join(id);
        if !is_anthropic_credential_file_name(&path)
            || path.file_name().and_then(|name| name.to_str()) != Some(id)
        {
            return Ok(false);
        }
        let Some(_credential_lock) = try_lock_anthropic_oauth_credential(&path)? else {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "Anthropic OAuth account is being refreshed; retry deletion",
            ));
        };
        let credential = match load_anthropic_oauth_credential(&path) {
            Ok(credential) => credential,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error),
        };
        let loaded = load_anthropic_oauth_credentials(directory)?;
        if !loaded.accounts.iter().any(|account| {
            account_id(&account.source_path) == id && account.credential == credential
        }) {
            return Ok(false);
        }

        let mut settings = load_account_settings(directory)?;
        if settings.selected_account.as_deref() == Some(id) && loaded.accounts.len() > 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "select another Anthropic OAuth account before deleting the active account",
            ));
        }
        settings.account_names.remove(id);
        if settings.selected_account.as_deref() == Some(id) {
            settings.selected_account = None;
            settings.selection_explicit = true;
        }
        increment_selection_generation(&mut settings)?;
        persist_account_settings(directory, &settings)?;
        fs::remove_file(path)?;
        Ok(true)
    })
}

fn with_account_settings_lock<T>(
    directory: &Path,
    operation: impl FnOnce() -> io::Result<T>,
) -> io::Result<T> {
    fs::create_dir_all(directory)?;
    set_private_directory_permissions(directory)?;
    let lock_path = directory.join(ANTHROPIC_ACCOUNT_SETTINGS_LOCK_FILE);
    let lock_file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)?;
    set_private_file_permissions(&lock_path)?;
    lock_file.lock()?;
    operation()
}

fn increment_selection_generation(settings: &mut AnthropicOAuthAccountSettings) -> io::Result<()> {
    settings.selection_generation = settings
        .selection_generation
        .checked_add(1)
        .ok_or_else(|| io::Error::other("Anthropic OAuth selection generation overflow"))?;
    Ok(())
}

fn load_account_settings(directory: &Path) -> io::Result<AnthropicOAuthAccountSettings> {
    let path = directory.join(ANTHROPIC_ACCOUNT_SETTINGS_FILE);
    match fs::read_to_string(path) {
        Ok(contents) => serde_json::from_str(&contents)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Ok(AnthropicOAuthAccountSettings::default())
        }
        Err(error) => Err(error),
    }
}

fn persist_account_settings(
    directory: &Path,
    settings: &AnthropicOAuthAccountSettings,
) -> io::Result<()> {
    fs::create_dir_all(directory)?;
    set_private_directory_permissions(directory)?;
    let contents = serde_json::to_string_pretty(settings)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let path = directory.join(ANTHROPIC_ACCOUNT_SETTINGS_FILE);
    write_atomically(&path, &contents)?;
    set_private_file_permissions(&path)
}

fn account_id(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_string()
}

fn named_account_id(name: &str) -> String {
    let digest = Sha256::digest(name.as_bytes());
    let hash = digest
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    format!("anthropic-{hash}.json")
}

pub fn load_anthropic_oauth_credentials(directory: &Path) -> io::Result<AnthropicCredentialLoad> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(AnthropicCredentialLoad {
                accounts: Vec::new(),
                failures: Vec::new(),
            });
        }
        Err(error) => return Err(error),
    };
    let mut paths = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| is_anthropic_credential_path(path))
        .collect::<Vec<_>>();
    paths.sort();

    let mut accounts = Vec::new();
    let mut failures = Vec::new();
    for path in paths {
        match load_anthropic_oauth_credential(&path) {
            Ok(credential) => accounts.push(AnthropicOAuthAccount {
                credential,
                source_path: path,
            }),
            Err(error) => failures.push(AnthropicCredentialLoadFailure {
                path,
                message: error.to_string(),
            }),
        }
    }
    Ok(AnthropicCredentialLoad { accounts, failures })
}

/// Removes valid Xkodr-managed Anthropic OAuth credential files from `directory`.
///
/// Files for other providers are left untouched. Returns whether any credential
/// files were removed.
pub fn clear_anthropic_oauth_credentials(directory: &Path) -> io::Result<bool> {
    with_account_settings_lock(directory, || {
        let credentials = take_anthropic_oauth_credentials(directory)?;
        let mut settings = load_account_settings(directory)?;
        settings.account_names.clear();
        settings.selected_account = None;
        settings.selection_explicit = true;
        increment_selection_generation(&mut settings)?;
        persist_account_settings(directory, &settings)?;
        Ok(!credentials.is_empty())
    })
}

/// Removes and returns valid Xkodr-managed Anthropic OAuth credential files.
///
/// Files for other providers and malformed files are left untouched. Credential
/// files that cannot be read cause the operation to fail before any file is
/// removed.
pub fn take_anthropic_oauth_credentials(
    directory: &Path,
) -> io::Result<Vec<AnthropicOAuthAccount>> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut credentials = Vec::new();
    for entry in entries {
        let path = entry?.path();
        if !is_anthropic_credential_file_name(&path) {
            continue;
        }
        let metadata = fs::metadata(&path)?;
        if !metadata.is_file() {
            continue;
        }
        match load_anthropic_oauth_credential(&path) {
            Ok(credential) => credentials.push(AnthropicOAuthAccount {
                credential,
                source_path: path,
            }),
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {}
            Err(error) => return Err(error),
        }
    }
    for credential in &credentials {
        if let Err(remove_error) = fs::remove_file(&credential.source_path) {
            if let Err(restore_error) = restore_anthropic_oauth_credentials(&credentials) {
                return Err(io::Error::other(format!(
                    "failed to remove Anthropic OAuth credentials: {remove_error}; failed to restore credentials: {restore_error}"
                )));
            }
            return Err(remove_error);
        }
    }
    Ok(credentials)
}

/// Restores Anthropic OAuth credentials previously returned by
/// [`take_anthropic_oauth_credentials`].
pub fn restore_anthropic_oauth_credentials(
    credentials: &[AnthropicOAuthAccount],
) -> io::Result<()> {
    for credential in credentials {
        persist_anthropic_oauth_credential(&credential.source_path, &credential.credential)?;
    }
    Ok(())
}

pub fn persist_anthropic_oauth_credential(
    path: &Path,
    credential: &AnthropicOAuthCredential,
) -> io::Result<()> {
    let _credential_lock = lock_anthropic_oauth_credential(path)?;
    persist_anthropic_oauth_credential_locked(path, credential)
}

pub(crate) fn lock_anthropic_oauth_credential(path: &Path) -> io::Result<fs::File> {
    let (lock_path, lock_file) = open_anthropic_oauth_credential_lock(path)?;
    lock_file.lock()?;
    set_private_file_permissions(&lock_path)?;
    Ok(lock_file)
}

fn try_lock_anthropic_oauth_credential(path: &Path) -> io::Result<Option<fs::File>> {
    let (lock_path, lock_file) = open_anthropic_oauth_credential_lock(path)?;
    match lock_file.try_lock() {
        Ok(()) => {
            set_private_file_permissions(&lock_path)?;
            Ok(Some(lock_file))
        }
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn open_anthropic_oauth_credential_lock(path: &Path) -> io::Result<(PathBuf, fs::File)> {
    let parent = path.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Anthropic OAuth credential path has no parent directory",
        )
    })?;
    fs::create_dir_all(parent)?;
    set_private_directory_permissions(parent)?;
    let name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Anthropic OAuth credential path has no file name",
        )
    })?;
    let name = name.to_string_lossy();
    let lock_path = parent.join(format!(".{name}.lock"));
    let lock_file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)?;
    set_private_file_permissions(&lock_path)?;
    Ok((lock_path, lock_file))
}

pub(crate) fn persist_anthropic_oauth_credential_locked(
    path: &Path,
    credential: &AnthropicOAuthCredential,
) -> io::Result<()> {
    let stored = StoredAnthropicOAuthCredential {
        access_token: credential.access_token.clone(),
        refresh_token: credential.refresh_token.clone(),
        email: credential.email.clone(),
        expires_at: credential.expires_at.clone(),
        account_id: credential.account_id.clone(),
        last_refresh_at: credential.last_refresh_at.clone(),
        credential_type: Some("anthropic".to_string()),
    };
    let contents = serde_json::to_string_pretty(&stored)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
        set_private_directory_permissions(parent)?;
    }
    write_atomically(path, &contents)?;
    set_private_file_permissions(path)
}

fn is_anthropic_credential_path(path: &Path) -> bool {
    path.is_file() && is_anthropic_credential_file_name(path)
}

fn is_anthropic_credential_file_name(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    name.ends_with(".json") && (name.starts_with("anthropic-") || name.starts_with("claude-"))
}

pub(crate) fn load_anthropic_oauth_credential(path: &Path) -> io::Result<AnthropicOAuthCredential> {
    let contents = fs::read_to_string(path)?;
    let stored: StoredAnthropicOAuthCredential = serde_json::from_str(&contents)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    if stored
        .credential_type
        .as_deref()
        .is_some_and(|kind| kind != "anthropic" && kind != "claude")
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "credential type must be `anthropic` or `claude`",
        ));
    }
    for (field, value) in [
        ("access_token", stored.access_token.as_str()),
        ("refresh_token", stored.refresh_token.as_str()),
        ("email", stored.email.as_str()),
        ("expires_at", stored.expires_at.as_str()),
    ] {
        if value.trim().is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{field} must not be empty"),
            ));
        }
    }

    Ok(AnthropicOAuthCredential {
        access_token: stored.access_token,
        refresh_token: stored.refresh_token,
        account_id: if stored.account_id.is_empty() {
            stored.email.clone()
        } else {
            stored.account_id
        },
        email: stored.email,
        expires_at: stored.expires_at,
        last_refresh_at: stored.last_refresh_at,
    })
}

#[cfg(unix)]
fn set_private_directory_permissions(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
fn set_private_directory_permissions(_path: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(unix)]
fn set_private_file_permissions(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn set_private_file_permissions(_path: &Path) -> io::Result<()> {
    Ok(())
}

fn unavailable_account(state: &PoolState, now: Instant) -> AnthropicAccountUnavailable {
    let selected = state.accounts.iter().min_by_key(|account| {
        (
            failure_priority(
                account
                    .last_failure_kind
                    .unwrap_or(AnthropicAccountFailureKind::Network),
            ),
            account.cooldown_until.saturating_duration_since(now),
        )
    });
    let failure_kind = selected.and_then(|account| account.last_failure_kind);
    let retry_after = selected.and_then(|account| {
        let kind = account.last_failure_kind?;
        (!matches!(
            kind,
            AnthropicAccountFailureKind::Auth | AnthropicAccountFailureKind::Forbidden
        ))
        .then(|| account.cooldown_until.saturating_duration_since(now))
    });
    AnthropicAccountUnavailable {
        failure_kind,
        retry_after,
    }
}

fn failure_priority(kind: AnthropicAccountFailureKind) -> u8 {
    match kind {
        AnthropicAccountFailureKind::RateLimit => 0,
        AnthropicAccountFailureKind::Server => 1,
        AnthropicAccountFailureKind::Network => 2,
        AnthropicAccountFailureKind::Forbidden => 3,
        AnthropicAccountFailureKind::Auth => 4,
    }
}

fn failure_backoff(kind: AnthropicAccountFailureKind, failure_count: u32) -> Duration {
    let (base, max) = match kind {
        AnthropicAccountFailureKind::RateLimit => {
            (Duration::from_secs(60), Duration::from_secs(900))
        }
        AnthropicAccountFailureKind::Auth | AnthropicAccountFailureKind::Forbidden => {
            (Duration::from_secs(600), Duration::from_secs(3600))
        }
        AnthropicAccountFailureKind::Server | AnthropicAccountFailureKind::Network => {
            (Duration::from_secs(5), Duration::from_secs(300))
        }
    };
    base.saturating_mul(2u32.saturating_pow(failure_count.saturating_sub(1)))
        .min(max)
}

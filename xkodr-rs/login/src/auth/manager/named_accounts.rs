use super::*;
use std::collections::BTreeMap;
use std::io;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenAiAccountKind {
    ApiKey,
    OAuth,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenAiAccount {
    pub name: String,
    pub active: bool,
    pub kind: OpenAiAccountKind,
}

#[derive(Default, Deserialize, Serialize)]
struct AccountIndex {
    names: BTreeMap<String, String>,
    active: Option<String>,
    #[serde(default)]
    selected: bool,
    #[serde(default)]
    generation: u64,
}

fn index_path(home: &Path) -> PathBuf {
    home.join("openai-accounts.json")
}

fn read_index(home: &Path) -> io::Result<AccountIndex> {
    match std::fs::read(index_path(home)) {
        Ok(data) => serde_json::from_slice(&data).map_err(io::Error::other),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(AccountIndex::default()),
        Err(err) => Err(err),
    }
}

fn write_index(home: &Path, index: &AccountIndex) -> io::Result<()> {
    static NEXT_ID: AtomicU64 = AtomicU64::new(0);
    let tmp = home.join(format!(
        ".openai-accounts-{}-{}",
        std::process::id(),
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    ));
    let data = serde_json::to_vec(index)?;
    std::fs::write(&tmp, data)?;
    if let Err(err) = std::fs::rename(&tmp, index_path(home)) {
        let _ = std::fs::remove_file(tmp);
        return Err(err);
    }
    Ok(())
}

pub(super) fn lock_index(home: &Path) -> io::Result<std::fs::File> {
    std::fs::create_dir_all(home)?;
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(home.join("openai-accounts.lock"))?;
    file.try_lock().map_err(io::Error::other)?;
    Ok(file)
}

pub(super) fn lock_auth(home: &Path) -> io::Result<std::fs::File> {
    std::fs::create_dir_all(home)?;
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(home.join("auth-refresh.lock"))?;
    file.lock()?;
    Ok(file)
}

pub(super) fn try_lock_auth(home: &Path) -> io::Result<std::fs::File> {
    std::fs::create_dir_all(home)?;
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(home.join("auth-refresh.lock"))?;
    file.try_lock().map_err(io::Error::other)?;
    Ok(file)
}

pub(super) fn selected_home(home: &Path) -> io::Result<Option<PathBuf>> {
    let index = read_index(home)?;
    if !index.selected {
        return Ok(None);
    }
    match index.active {
        None => Ok(Some(home.to_path_buf())),
        Some(name) => index
            .names
            .get(&name)
            .map(|id| Some(named_home(home, id)))
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "selected account is missing")
            }),
    }
}

pub(super) fn validate_workspace(auth: &AuthDotJson, allowed: Option<&[String]>) -> io::Result<()> {
    if auth.resolved_mode() == AuthMode::Chatgpt
        && let Some(allowed) = allowed
    {
        let workspace = auth
            .tokens
            .as_ref()
            .and_then(|tokens| tokens.id_token.chatgpt_account_id.as_deref());
        if !workspace.is_some_and(|workspace| allowed.iter().any(|id| id == workspace)) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "account does not match the required ChatGPT workspace",
            ));
        }
    }
    Ok(())
}

fn named_home(home: &Path, id: &str) -> PathBuf {
    home.join("openai-accounts").join(id)
}

pub(super) fn account_home(home: &Path, name: &str) -> io::Result<PathBuf> {
    if name == "Default" {
        return Ok(home.to_path_buf());
    }
    read_index(home)?
        .names
        .get(name)
        .map(|id| named_home(home, id))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "account not found"))
}

impl AuthManager {
    pub(super) fn selected_auth_mode(&self) -> Option<Option<AuthMode>> {
        if self.named_account_override.is_some() {
            return Some(self.auth_cached().as_ref().map(XkodrAuth::api_auth_mode));
        }
        if self.has_external_auth() || read_xkodr_access_token_from_env().is_some() {
            return None;
        }
        let home = match selected_home(&self.xkodr_home) {
            Ok(Some(home)) => home,
            Ok(None) => return None,
            Err(_) => return Some(None),
        };
        let ephemeral = create_auth_storage(
            self.xkodr_home.clone(),
            AuthCredentialsStoreMode::Ephemeral,
            self.keyring_backend_kind,
        );
        if ephemeral.load().ok().flatten().is_some() {
            return None;
        }
        let storage = create_auth_storage(
            home,
            self.auth_credentials_store_mode,
            self.keyring_backend_kind,
        );
        Some(storage.load().ok().flatten().and_then(|auth| {
            let mode = auth.resolved_mode();
            let forced = match self.forced_login_method.read() {
                Ok(value) => *value,
                Err(_) => return None,
            };
            let allowed = !matches!(
                (forced, mode),
                (Some(ForcedLoginMethod::Api), AuthMode::Chatgpt)
                    | (Some(ForcedLoginMethod::Chatgpt), AuthMode::ApiKey)
            );
            (allowed && self.validate_account_workspace(&auth).is_ok()).then_some(mode)
        }))
    }

    pub fn account_home(&self, name: &str) -> io::Result<PathBuf> {
        if name.trim().is_empty() || name.trim() != name || name == "Default" || name.len() > 128 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "account name must be at most 128 bytes, nonempty, and cannot be Default",
            ));
        }
        let index = read_index(&self.xkodr_home)?;
        if index.names.contains_key(name) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "account already exists",
            ));
        }
        let parent = self.xkodr_home.join("openai-accounts");
        std::fs::create_dir_all(&parent)?;
        loop {
            let home = parent.join(format!("{:032x}", rand::random::<u128>()));
            match std::fs::create_dir(&home) {
                Ok(()) => {
                    std::fs::write(
                        home.join("selection-generation"),
                        index.generation.to_string(),
                    )?;
                    return Ok(home);
                }
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            }
        }
    }

    pub fn discard_pending_account(&self, home: &Path) -> io::Result<()> {
        let id = home
            .file_name()
            .and_then(|id| id.to_str())
            .filter(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid account home"))?;
        if home.parent() != Some(self.xkodr_home.join("openai-accounts").as_path()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid account home",
            ));
        }
        let _guard = lock_index(&self.xkodr_home)?;
        if read_index(&self.xkodr_home)?
            .names
            .values()
            .any(|saved_id| saved_id == id)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "cannot discard a saved account",
            ));
        }
        create_auth_storage(
            home.to_path_buf(),
            self.auth_credentials_store_mode,
            self.keyring_backend_kind,
        )
        .delete()?;
        match std::fs::remove_dir_all(home) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err),
        }
    }

    pub fn list_accounts(&self) -> io::Result<Vec<OpenAiAccount>> {
        let index = read_index(&self.xkodr_home)?;
        let mut accounts = Vec::new();
        for (name, home) in std::iter::once(("Default".to_string(), self.xkodr_home.clone())).chain(
            index
                .names
                .iter()
                .map(|(name, id)| (name.clone(), named_home(&self.xkodr_home, id))),
        ) {
            let storage = create_auth_storage(
                home,
                self.auth_credentials_store_mode,
                self.keyring_backend_kind,
            );
            let Some(auth) = storage.load()? else {
                continue;
            };
            let kind = match auth.resolved_mode() {
                AuthMode::ApiKey => OpenAiAccountKind::ApiKey,
                AuthMode::Chatgpt => OpenAiAccountKind::OAuth,
                _ => continue,
            };
            let active = index.active.as_deref().unwrap_or("Default") == name;
            accounts.push(OpenAiAccount { name, active, kind });
        }
        Ok(accounts)
    }

    fn validate_account_workspace(&self, auth: &AuthDotJson) -> io::Result<()> {
        validate_workspace(auth, self.forced_chatgpt_workspace_id().as_deref())
    }

    pub async fn add_account(&self, name: &str, home: &Path) -> io::Result<()> {
        if self.has_external_auth() {
            return Err(io::Error::other("external auth is active"));
        }
        let id = home
            .file_name()
            .and_then(|id| id.to_str())
            .filter(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid account home"))?;
        if name.trim().is_empty()
            || name.trim() != name
            || name == "Default"
            || name.len() > 128
            || home.parent() != Some(self.xkodr_home.join("openai-accounts").as_path())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid account name or home",
            ));
        }
        let generation: u64 = std::fs::read_to_string(home.join("selection-generation"))?
            .parse()
            .map_err(io::Error::other)?;
        let storage = create_auth_storage(
            home.to_path_buf(),
            self.auth_credentials_store_mode,
            self.keyring_backend_kind,
        );
        let auth = storage
            .load()?
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "account has not logged in"))?;
        if !matches!(auth.resolved_mode(), AuthMode::ApiKey | AuthMode::Chatgpt) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "unsupported account type",
            ));
        }
        {
            let _guard = lock_index(&self.xkodr_home)?;
            let mut index = read_index(&self.xkodr_home)?;
            if index.names.contains_key(name) {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "account already exists",
                ));
            }
            self.validate_account_workspace(&auth)?;
            index.names.insert(name.to_string(), id.to_string());
            if index.generation == generation {
                index.active = Some(name.to_string());
                index.selected = true;
                index.generation = index.generation.wrapping_add(1);
            }
            write_index(&self.xkodr_home, &index)?;
        }
        self.reload().await;
        Ok(())
    }

    pub async fn guarded_logout_with_revoke(&self) -> io::Result<bool> {
        let _guard = lock_index(&self.xkodr_home)?;
        if read_index(&self.xkodr_home)?.active.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "switch to the Default account before logging out; remove named accounts from model manager",
            ));
        }
        let _auth_lock = try_lock_auth(&self.xkodr_home)?;
        self.reload().await;
        let auth = self
            .auth_cached()
            .and_then(|auth| auth.get_current_auth_json());
        if let Err(err) = revoke_auth_tokens(auth.as_ref(), self.auth_route_config.as_ref()).await {
            tracing::warn!("failed to revoke auth tokens during logout: {err}");
        }
        let removed = logout_all_stores_unlocked(
            &self.xkodr_home,
            self.auth_credentials_store_mode,
            self.keyring_backend_kind,
        )?;
        self.clear_external_auth();
        self.reload().await;
        Ok(removed)
    }

    pub fn selection_generation(&self) -> io::Result<u64> {
        Ok(read_index(&self.xkodr_home)?.generation)
    }

    pub fn named_account_selected(&self) -> io::Result<bool> {
        Ok(read_index(&self.xkodr_home)?.active.is_some())
    }

    pub async fn switch_account_if_generation(
        &self,
        name: &str,
        generation: u64,
        expected_kind: OpenAiAccountKind,
    ) -> io::Result<bool> {
        if self.has_external_auth() {
            return Err(io::Error::other("external auth is active"));
        }
        {
            let _guard = lock_index(&self.xkodr_home)?;
            let mut index = read_index(&self.xkodr_home)?;
            if index.generation != generation {
                return Ok(false);
            }
            let home = if name == "Default" {
                self.xkodr_home.clone()
            } else if let Some(id) = index.names.get(name) {
                named_home(&self.xkodr_home, id)
            } else {
                return Err(io::Error::new(io::ErrorKind::NotFound, "account not found"));
            };
            let _auth_lock = try_lock_auth(&home)?;
            let auth = create_auth_storage(
                home,
                self.auth_credentials_store_mode,
                self.keyring_backend_kind,
            )
            .load()?
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "account has no credentials"))?;
            let actual_kind = match auth.resolved_mode() {
                AuthMode::ApiKey => OpenAiAccountKind::ApiKey,
                AuthMode::Chatgpt => OpenAiAccountKind::OAuth,
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "unsupported account type",
                    ));
                }
            };
            if actual_kind != expected_kind {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "account type changed",
                ));
            }
            self.validate_account_workspace(&auth)?;
            index.active = (name != "Default").then(|| name.to_string());
            index.selected = true;
            index.generation = index.generation.wrapping_add(1);
            write_index(&self.xkodr_home, &index)?;
        }
        self.reload().await;
        Ok(true)
    }

    pub async fn switch_account(
        &self,
        name: &str,
        expected_kind: OpenAiAccountKind,
    ) -> io::Result<()> {
        if self.has_external_auth() {
            return Err(io::Error::other("external auth is active"));
        }
        {
            let _guard = lock_index(&self.xkodr_home)?;
            let mut index = read_index(&self.xkodr_home)?;
            let home = if name == "Default" {
                self.xkodr_home.clone()
            } else if let Some(id) = index.names.get(name) {
                named_home(&self.xkodr_home, id)
            } else {
                return Err(io::Error::new(io::ErrorKind::NotFound, "account not found"));
            };
            let _auth_lock = try_lock_auth(&home)?;
            let auth = create_auth_storage(
                home,
                self.auth_credentials_store_mode,
                self.keyring_backend_kind,
            )
            .load()?
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "account has no credentials"))?;
            let actual_kind = match auth.resolved_mode() {
                AuthMode::ApiKey => OpenAiAccountKind::ApiKey,
                AuthMode::Chatgpt => OpenAiAccountKind::OAuth,
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "unsupported account type",
                    ));
                }
            };
            if actual_kind != expected_kind {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "account type changed",
                ));
            }
            self.validate_account_workspace(&auth)?;
            index.active = (name != "Default").then(|| name.to_string());
            index.selected = true;
            index.generation = index.generation.wrapping_add(1);
            write_index(&self.xkodr_home, &index)?;
        }
        self.reload().await;
        Ok(())
    }

    pub async fn delete_account(&self, name: &str) -> io::Result<bool> {
        let removed = {
            let _guard = lock_index(&self.xkodr_home)?;
            let mut index = read_index(&self.xkodr_home)?;
            let home = if name == "Default" {
                self.xkodr_home.clone()
            } else if let Some(id) = index.names.get(name) {
                named_home(&self.xkodr_home, id)
            } else {
                return Ok(false);
            };
            let active = index.active.as_deref().unwrap_or("Default") == name;
            if active && self.list_accounts()?.len() > 1 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "switch accounts before deleting the active account",
                ));
            }
            let _auth_lock = try_lock_auth(&home)?;
            let removed = create_auth_storage(
                home,
                self.auth_credentials_store_mode,
                self.keyring_backend_kind,
            )
            .delete()?;
            index.names.remove(name);
            if active {
                index.active = None;
                index.selected = true;
                index.generation = index.generation.wrapping_add(1);
            }
            write_index(&self.xkodr_home, &index)?;
            removed
        };
        self.reload().await;
        Ok(removed)
    }
}

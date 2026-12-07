//! Encrypted credential storage for router-owned external classifiers.

use std::path::Path;

use xkodr_secrets::SecretName;
use xkodr_secrets::SecretScope;
use xkodr_secrets::SecretsBackendKind;
use xkodr_secrets::SecretsManager;

const JEV_API_KEY_SECRET: &str = "MODEL_ROUTER_JEV_API_KEY";

pub(crate) fn load_jev_api_key(xkodr_home: &Path) -> Option<String> {
    let secret_name = SecretName::new(JEV_API_KEY_SECRET).ok()?;
    SecretsManager::new(xkodr_home.to_path_buf(), SecretsBackendKind::Local)
        .get(&SecretScope::Global, &secret_name)
        .ok()
        .flatten()
}

pub(crate) fn store_jev_api_key(xkodr_home: &Path, api_key: &str) -> Result<(), ()> {
    let secret_name = SecretName::new(JEV_API_KEY_SECRET).map_err(|_| ())?;
    SecretsManager::new(xkodr_home.to_path_buf(), SecretsBackendKind::Local)
        .set(&SecretScope::Global, &secret_name, api_key)
        .map_err(|_| ())
}

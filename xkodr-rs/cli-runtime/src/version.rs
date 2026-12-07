use std::sync::OnceLock;

static XKODR_CLI_VERSION: OnceLock<&'static str> = OnceLock::new();

pub(crate) fn set_xkodr_cli_version(version: &'static str) {
    let configured_version = XKODR_CLI_VERSION.get_or_init(|| version);
    assert_eq!(
        *configured_version, version,
        "Xkodr CLI version must not change while the process is running"
    );
}

pub(crate) fn xkodr_cli_version() -> &'static str {
    XKODR_CLI_VERSION
        .get()
        .copied()
        .unwrap_or(env!("CARGO_PKG_VERSION"))
}

use std::process::Command;

use anyhow::Result;
use tempfile::TempDir;

#[test]
fn strict_config_rejects_unknown_config_fields_for_standalone_app_server() -> Result<()> {
    let xkodr_home = TempDir::new()?;
    std::fs::write(
        xkodr_home.path().join("config.toml"),
        r#"
foo = "bar"
"#,
    )?;

    let output = Command::new(xkodr_utils_cargo_bin::cargo_bin("xkodr-app-server")?)
        .env("XKODR_HOME", xkodr_home.path())
        .env(
            "XKODR_APP_SERVER_MANAGED_CONFIG_PATH",
            xkodr_home.path().join("managed_config.toml"),
        )
        .args(["--strict-config", "--listen", "off"])
        .output()?;

    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr)?;
    assert!(
        stderr.contains("unknown configuration field `foo`"),
        "expected strict config error in stderr, got: {stderr}"
    );

    Ok(())
}

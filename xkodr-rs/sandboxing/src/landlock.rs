use std::path::Path;
use xkodr_protocol::models::PermissionProfile;

/// Basename used when the Xkodr executable self-invokes as the Linux sandbox
/// helper.
pub const XKODR_LINUX_SANDBOX_ARG0: &str = "xkodr-linux-sandbox";

/// Converts the permission profile into the CLI invocation for
/// `xkodr-linux-sandbox`.
///
/// The helper performs the actual sandboxing (bubblewrap + seccomp) after
/// parsing these arguments. The profile JSON flag is emitted before helper
/// feature flags so the argv order matches the helper's CLI shape.
pub fn create_linux_sandbox_command_args_for_permission_profile(
    command: Vec<String>,
    command_cwd: &Path,
    permission_profile: &PermissionProfile,
    sandbox_policy_cwd: &Path,
) -> Vec<String> {
    let permission_profile_json = serde_json::to_string(permission_profile)
        .unwrap_or_else(|err| panic!("failed to serialize permission profile: {err}"));
    let sandbox_policy_cwd = sandbox_policy_cwd
        .to_str()
        .unwrap_or_else(|| panic!("cwd must be valid UTF-8"))
        .to_string();
    let command_cwd = command_cwd
        .to_str()
        .unwrap_or_else(|| panic!("command cwd must be valid UTF-8"))
        .to_string();

    let mut linux_cmd: Vec<String> = vec![
        "--sandbox-policy-cwd".to_string(),
        sandbox_policy_cwd,
        "--command-cwd".to_string(),
        command_cwd,
        "--permission-profile".to_string(),
        permission_profile_json,
        "--".to_string(),
    ];
    linux_cmd.extend(command);
    linux_cmd
}

use xkodr_features::Feature;
use xkodr_features::Features;
use xkodr_protocol::config_types::ModeKind;
use xkodr_protocol::openai_models::ConfigShellToolType;
use xkodr_protocol::openai_models::ModelInfo;
pub fn request_user_input_available_modes(features: &Features) -> Vec<ModeKind> {
    // Plan is no longer offered in the TUI, but app-server clients may still request it.
    [ModeKind::Default, ModeKind::Plan]
        .into_iter()
        .filter(|mode| {
            mode.allows_request_user_input()
                || (features.enabled(Feature::DefaultModeRequestUserInput)
                    && *mode == ModeKind::Default)
        })
        .collect()
}

pub fn shell_type_for_model_and_features(
    model_info: &ModelInfo,
    features: &Features,
) -> ConfigShellToolType {
    let unified_exec_enabled =
        features.enabled(Feature::ShellTool) && features.enabled(Feature::UnifiedExec);
    let model_shell_type = match model_info.shell_type {
        ConfigShellToolType::UnifiedExec if !unified_exec_enabled => {
            ConfigShellToolType::ShellCommand
        }
        ConfigShellToolType::Default | ConfigShellToolType::Local => {
            ConfigShellToolType::ShellCommand
        }
        other => other,
    };
    if !features.enabled(Feature::ShellTool) {
        ConfigShellToolType::Disabled
    } else if unified_exec_enabled {
        if xkodr_utils_pty::conpty_supported() {
            ConfigShellToolType::UnifiedExec
        } else {
            ConfigShellToolType::ShellCommand
        }
    } else {
        model_shell_type
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolEnvironmentMode {
    None,
    Single,
    Multiple,
}

impl ToolEnvironmentMode {
    pub fn from_count(count: usize) -> Self {
        match count {
            0 => Self::None,
            1 => Self::Single,
            _ => Self::Multiple,
        }
    }

    pub fn has_environment(self) -> bool {
        !matches!(self, Self::None)
    }
}

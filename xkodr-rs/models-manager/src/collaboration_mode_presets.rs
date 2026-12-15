use xkodr_protocol::config_types::CollaborationModeMask;
use xkodr_protocol::config_types::ModeKind;

pub fn builtin_collaboration_mode_presets() -> Vec<CollaborationModeMask> {
    vec![CollaborationModeMask {
        name: ModeKind::Default.display_name().to_string(),
        mode: Some(ModeKind::Default),
        model: None,
        reasoning_effort: None,
        // Clear any mode instructions persisted by older Plan-mode threads.
        developer_instructions: Some(None),
    }]
}

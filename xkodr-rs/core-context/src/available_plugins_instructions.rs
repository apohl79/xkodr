use xkodr_protocol::protocol::PLUGINS_INSTRUCTIONS_CLOSE_TAG;
use xkodr_protocol::protocol::PLUGINS_INSTRUCTIONS_OPEN_TAG;

use super::ContextualUserFragment;

#[derive(Debug, Clone, PartialEq)]
pub struct AvailablePluginsInstructions;

impl ContextualUserFragment for AvailablePluginsInstructions {
    fn role(&self) -> &'static str {
        "developer"
    }

    fn markers(&self) -> (&'static str, &'static str) {
        Self::type_markers()
    }

    fn type_markers() -> (&'static str, &'static str) {
        (
            PLUGINS_INSTRUCTIONS_OPEN_TAG,
            PLUGINS_INSTRUCTIONS_CLOSE_TAG,
        )
    }

    fn body(&self) -> String {
        "\n## Plugins\nPlugins bundle skills, MCP servers, and apps. They are not invoked directly; use their skills (prefixed `plugin_name:`) and tools. When the user names a plugin, prefer its capabilities; if it has none for the task, say so and continue.\n".to_string()
    }
}

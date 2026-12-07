use crate::session::session::Session;
use crate::session::step_context::StepContext;

pub(crate) type ToolInvocation = xkodr_core_tool_runtime::ToolInvocation<Session, StepContext>;

impl xkodr_core_tool_runtime::ToolStepContext for StepContext {
    fn turn_context(&self) -> std::sync::Arc<xkodr_core_turn_context::TurnContext> {
        std::sync::Arc::clone(&self.turn)
    }
}

pub use xkodr_core_tool_runtime::AbortedToolOutput;
pub use xkodr_core_tool_runtime::ApplyPatchToolOutput;
pub use xkodr_core_tool_runtime::ExecCommandToolOutput;
pub use xkodr_core_tool_runtime::FunctionToolOutput;
pub use xkodr_core_tool_runtime::McpToolOutput;
pub(crate) use xkodr_core_tool_runtime::SharedTurnDiffTracker;
pub use xkodr_core_tool_runtime::ToolCallSource;
pub use xkodr_core_tool_runtime::ToolOutput;
pub use xkodr_core_tool_runtime::ToolPayload;
pub use xkodr_core_tool_runtime::boxed_tool_output;

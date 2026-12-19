use crate::function_tool::FunctionCallError;
use crate::tools::context::FunctionToolOutput;
use crate::tools::context::ToolInvocation;
use crate::tools::context::ToolPayload;
use crate::tools::context::boxed_tool_output;
use crate::tools::handlers::parse_arguments;
use crate::tools::registry::CoreToolRuntime;
use crate::tools::registry::ToolExecutor;
use serde::Deserialize;
use std::collections::BTreeMap;
use xkodr_tools::JsonSchema;
use xkodr_tools::ResponsesApiTool;
use xkodr_tools::ToolName;
use xkodr_tools::ToolSpec;

/// Stand-in written into recorded `role` calls so the role text never enters history.
pub(crate) const REDACTED_INSTRUCTIONS: &str = "[session-scoped]";

pub struct RoleHandler;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RoleArgs {
    instructions: String,
}

impl ToolExecutor<ToolInvocation> for RoleHandler {
    fn tool_name(&self) -> ToolName {
        ToolName::plain("role")
    }

    fn spec(&self) -> ToolSpec {
        ToolSpec::Function(ResponsesApiTool {
            name: "role".to_string(),
            description: "Set the role instructions for this session. They are included in subsequent sampling requests and do not persist after the session ends. Pass an empty string to clear them. Earlier role calls appear in history with redacted text; never copy that placeholder, always pass the full instructions.".to_string(),
            strict: false,
            defer_loading: None,
            parameters: JsonSchema::object(
                BTreeMap::from([("instructions".to_string(), JsonSchema::string(Some("Role instructions to set.".to_string())))]),
                Some(vec!["instructions".to_string()]),
                Some(false.into()),
            ),
            output_schema: None,
        })
    }

    fn handle(&self, invocation: ToolInvocation) -> xkodr_tools::ToolExecutorFuture<'_> {
        Box::pin(async move {
            let ToolInvocation {
                session, payload, ..
            } = invocation;
            let ToolPayload::Function { arguments } = payload else {
                return Err(FunctionCallError::RespondToModel(
                    "role received unsupported payload".to_string(),
                ));
            };
            let args: RoleArgs = parse_arguments(&arguments)?;
            if args.instructions == REDACTED_INSTRUCTIONS {
                return Err(FunctionCallError::RespondToModel(format!(
                    "`{REDACTED_INSTRUCTIONS}` is a redaction marker shown in history, not role text. Call role again with the full role instructions; the previous role is unchanged."
                )));
            }
            let bytes = args.instructions.len();
            session
                .set_role_instructions(Some(args.instructions))
                .await
                .map_err(FunctionCallError::RespondToModel)?;
            Ok(boxed_tool_output(FunctionToolOutput::from_text(
                format!("Role instructions updated ({bytes} bytes)."),
                /*success*/ Some(true),
            )))
        })
    }
}

impl CoreToolRuntime for RoleHandler {}

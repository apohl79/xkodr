use crate::session::session::Session;
use crate::session::turn_context::TurnContext;
use crate::tools::registry::CoreToolRuntime;
use futures::future::BoxFuture;
use xkodr_protocol::config_types::CollaborationMode;
use xkodr_protocol::request_user_input::RequestUserInputArgs;
use xkodr_protocol::request_user_input::RequestUserInputResponse;

pub use xkodr_core_tool_runtime::RequestUserInputHandler;

impl xkodr_core_tool_runtime::RequestUserInputHost for Session {
    fn collaboration_mode(&self) -> BoxFuture<'_, CollaborationMode> {
        Box::pin(Session::collaboration_mode(self))
    }

    fn request_user_input<'a>(
        &'a self,
        turn: &'a TurnContext,
        call_id: String,
        args: RequestUserInputArgs,
    ) -> BoxFuture<'a, Option<RequestUserInputResponse>> {
        Box::pin(Session::request_user_input(self, turn, call_id, args))
    }
}

impl CoreToolRuntime for RequestUserInputHandler {}

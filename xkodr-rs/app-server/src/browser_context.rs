//! Live desktop placement, independent of whether any website panels exist.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde_json::json;
use xkodr_exec_server::EnvironmentManager;
use xkodr_extension_api::ContextContributor;
use xkodr_extension_api::ExtensionFuture;
use xkodr_extension_api::PreviousWorldStateSection;
use xkodr_extension_api::RenderedWorldStateFragment;
use xkodr_extension_api::WorldStateContributionInput;
use xkodr_extension_api::WorldStateSectionContribution;

pub(crate) struct BrowserContext {
    pub(crate) home: PathBuf,
    pub(crate) environments: Arc<EnvironmentManager>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Placement {
    local_viewer: bool,
    remote_viewer: bool,
    local_renderer: bool,
}

impl ContextContributor for BrowserContext {
    fn contribute_world_state<'a>(
        &'a self,
        input: WorldStateContributionInput<'a>,
    ) -> ExtensionFuture<'a, Vec<WorldStateSectionContribution>> {
        Box::pin(async move {
            let thread = input.thread_id.to_string();
            let placement = tokio::time::timeout(
                Duration::from_millis(/*millis*/ 250),
                crate::browser_tools::request(&self.home, &thread, "placement", json!({})),
            )
            .await
            .ok()
            .and_then(Result::ok)
            .and_then(|value| serde_json::from_value::<Placement>(value).ok());
            let (viewers, renderer) = match placement {
                Some(placement) => {
                    let viewers = match (placement.local_viewer, placement.remote_viewer) {
                        (true, false) => "local (same machine)",
                        (false, true) => "remote (paired device)",
                        (true, true) => "both local and remote; active user unknown",
                        (false, false) => "none detected; user location unknown",
                    };
                    let renderer = if placement.local_renderer {
                        "available"
                    } else {
                        "unavailable"
                    };
                    (viewers, renderer)
                }
                None => ("unknown", "unknown"),
            };
            let execution = match input.environments {
                [selection] => match self.environments.get_environment(&selection.environment_id) {
                    Some(environment) if environment.is_remote() => {
                        "remote; loopback not established"
                    }
                    Some(_) => "session host",
                    None => "unknown",
                },
                [] => "none",
                _ => "multiple; verify the selected environment",
            };
            let body = format!(
                "Host GUI connections to this session: {viewers}. Execution: {execution}. Session-host browser renderer: {renderer}. For session-host loopback use open_on_session_host, not open."
            );
            let retained = body.clone();
            vec![WorldStateSectionContribution::new(
                "browser_panel_context",
                json!(body),
                move |previous| {
                    if matches!(previous, PreviousWorldStateSection::Known(value) if value == &body) {
                        return None;
                    }
                    Some(RenderedWorldStateFragment::new(
                        "developer",
                        ("<browser_panel_context>", "</browser_panel_context>"),
                        body.clone(),
                    ))
                },
            )
            .with_retained_fragment_matcher(move |role, text| {
                role == "developer" && text.contains(&retained)
            })]
        })
    }
}

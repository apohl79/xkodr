use agent_client_protocol::v1::schema::SessionConfigOption;
use agent_client_protocol::v1::schema::SessionConfigOptionCategory;
use agent_client_protocol::v1::schema::SessionConfigSelectOption;
use xkodr_app_server_protocol::Thread;

#[derive(Clone)]
pub(super) struct Route {
    pub model: String,
    pub provider: String,
}

pub(super) struct RouteOptions {
    pub models: Vec<String>,
    pub providers: Vec<String>,
}

pub(super) fn native_thread_meta(
    thread: &Thread,
) -> Option<serde_json::Map<String, serde_json::Value>> {
    serde_json::json!({
        "xkodr/nativeThread": {
            "threadId": thread.id,
            "ephemeral": thread.ephemeral,
            "rolloutPath": thread.path.as_ref().map(|path| path.to_string_lossy().into_owned()),
            "rolloutPresent": thread.path.as_ref().is_some_and(|path| path.is_file()),
        }
    })
    .as_object()
    .cloned()
}

impl RouteOptions {
    pub fn options(&self, route: &Route) -> Vec<SessionConfigOption> {
        let mut models = self.models.clone();
        if !models.contains(&route.model) {
            models.push(route.model.clone());
        }
        let mut providers = self.providers.clone();
        if !providers.contains(&route.provider) {
            providers.push(route.provider.clone());
        }
        vec![
            SessionConfigOption::select(
                "model",
                "Model",
                route.model.clone(),
                models
                    .into_iter()
                    .map(|model| SessionConfigSelectOption::new(model.clone(), model))
                    .collect::<Vec<_>>(),
            )
            .category(SessionConfigOptionCategory::Model)
            .description(
                "Required model; requests fail if the resolved route differs.".to_string(),
            ),
            SessionConfigOption::select(
                "provider",
                "Provider",
                route.provider.clone(),
                providers
                    .into_iter()
                    .map(|provider| SessionConfigSelectOption::new(provider.clone(), provider))
                    .collect::<Vec<_>>(),
            )
            .category(SessionConfigOptionCategory::ModelConfig)
            .description(
                "Required provider; requests fail if the resolved route differs.".to_string(),
            ),
        ]
    }
}

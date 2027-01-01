use std::sync::Arc;
use std::sync::Weak;

use xkodr_app_server_protocol::ServerNotification;
use xkodr_app_server_protocol::ThreadGoal;
use xkodr_app_server_protocol::ThreadGoalUpdatedNotification;
use xkodr_core::ThreadManager;
use xkodr_core::config::Config;
use xkodr_exec_server::EnvironmentManager;
use xkodr_extension_api::ExtensionEventSink;
use xkodr_extension_api::ExtensionRegistry;
use xkodr_extension_api::ExtensionRegistryBuilder;
use xkodr_goal_extension::GoalService;
use xkodr_login::AuthManager;
use xkodr_protocol::protocol::Event;
use xkodr_protocol::protocol::EventMsg;
use xkodr_rollout::state_db::StateDbHandle;
use xkodr_thread_store::ThreadStore;

use crate::outgoing_message::OutgoingMessageSender;
use crate::thread_state::ThreadListenerCommand;
use crate::thread_state::ThreadStateManager;

pub(crate) struct ThreadExtensionDependencies {
    pub(crate) home: std::path::PathBuf,
    pub(crate) event_sink: Arc<dyn ExtensionEventSink>,
    pub(crate) auth_manager: Arc<AuthManager>,
    pub(crate) state_db: Option<StateDbHandle>,
    pub(crate) thread_manager: Weak<ThreadManager>,
    pub(crate) goal_service: Arc<GoalService>,
    pub(crate) environment_manager: Arc<EnvironmentManager>,
    pub(crate) executor_skill_provider: Arc<dyn xkodr_skills_extension::SkillProvider>,
    /// Process-scoped persistence backend for extensions that need stored thread history.
    pub(crate) thread_store: Arc<dyn ThreadStore>,
}

pub(crate) fn thread_extensions(
    dependencies: ThreadExtensionDependencies,
) -> Arc<ExtensionRegistry<Config>> {
    let ThreadExtensionDependencies {
        home,
        event_sink,
        auth_manager,
        state_db,
        thread_manager,
        goal_service,
        environment_manager,
        executor_skill_provider,
        thread_store: _thread_store,
    } = dependencies;
    let mut builder = ExtensionRegistryBuilder::<Config>::with_event_sink(event_sink);
    if let Some(state_db) = state_db {
        xkodr_goal_extension::install_with_backend(
            &mut builder,
            state_db,
            xkodr_otel::global(),
            thread_manager,
            goal_service,
            |config: &Config| config.features.enabled(xkodr_features::Feature::Goals),
        );
    }
    builder.prompt_contributor(Arc::new(crate::browser_context::BrowserContext {
        home,
        environments: Arc::clone(&environment_manager),
    }));
    xkodr_mcp_extension::install_executor_plugins(&mut builder, environment_manager);
    xkodr_web_search_extension::install(&mut builder, auth_manager.clone());
    xkodr_image_generation_extension::install(&mut builder, auth_manager, |config: &Config| {
        Some(config.xkodr_home.clone())
    });
    let skill_providers = xkodr_skills_extension::SkillProviders::new()
        .with_executor_provider(executor_skill_provider)
        .with_host_provider(Arc::new(xkodr_skills_extension::HostSkillProvider::new()));
    xkodr_skills_extension::install_with_providers_and_metrics(
        &mut builder,
        skill_providers,
        xkodr_otel::global(),
        |config: &Config| xkodr_skills_extension::SkillsExtensionConfig {
            include_instructions: config.include_skill_instructions,
            bundled_skills_enabled: config.bundled_skills_enabled(),
            orchestrator_skills_enabled: config.orchestrator_skills_enabled,
            shadow_selection_enabled: config
                .features
                .enabled(xkodr_features::Feature::SkillSearch),
        },
    );
    Arc::new(builder.build())
}

pub(crate) fn app_server_extension_event_sink(
    outgoing: Arc<OutgoingMessageSender>,
    thread_state_manager: ThreadStateManager,
) -> Arc<dyn ExtensionEventSink> {
    Arc::new(AppServerExtensionEventSink {
        outgoing,
        thread_state_manager,
    })
}

struct AppServerExtensionEventSink {
    outgoing: Arc<OutgoingMessageSender>,
    thread_state_manager: ThreadStateManager,
}

impl ExtensionEventSink for AppServerExtensionEventSink {
    fn emit(&self, event: Event) {
        match event.msg {
            EventMsg::ThreadGoalUpdated(thread_goal_event) => {
                let thread_id = thread_goal_event.thread_id;
                let turn_id = thread_goal_event.turn_id;
                let goal: ThreadGoal = thread_goal_event.goal.into();
                if let Some(listener_command_tx) = self
                    .thread_state_manager
                    .current_listener_command_tx(thread_id)
                {
                    let command = ThreadListenerCommand::EmitThreadGoalUpdated {
                        turn_id: turn_id.clone(),
                        goal: goal.clone(),
                    };
                    if listener_command_tx.send(command).is_ok() {
                        return;
                    }
                    tracing::warn!(
                        "failed to enqueue extension goal update for {thread_id}: listener command channel is closed"
                    );
                }
                let outgoing = Arc::clone(&self.outgoing);
                tokio::spawn(async move {
                    outgoing
                        .send_server_notification(ServerNotification::ThreadGoalUpdated(
                            ThreadGoalUpdatedNotification {
                                thread_id: thread_id.to_string(),
                                turn_id,
                                goal,
                            },
                        ))
                        .await;
                });
            }
            msg => {
                tracing::debug!(event_id = %event.id, ?msg, "dropping unsupported extension event");
            }
        }
    }
}

use xkodr_app_server_protocol::ManagedModelSettings;
use xkodr_app_server_protocol::ManagedProviderSettings;
use xkodr_app_server_protocol::ModelManagerUpdateParams;

use super::AppEvent;
use super::ChatWidget;
use super::CustomPromptView;
use crate::app_event::ModelManagerSetting;
use crate::app_event::ModelManagerUiAction;
use crate::app_event::ProviderApiKey;
use crate::app_event_sender::AppEventSender;

impl ChatWidget {
    pub(super) fn open_model_manager_api_key_name_prompt(
        &mut self,
        provider: ManagedProviderSettings,
    ) {
        let provider_for_action = provider.clone();
        let app_event_tx = self.app_event_tx.clone();
        let view = CustomPromptView::new(
            format!("{} account name", provider.display_name),
            "Enter a name for this API-key account".to_string(),
            String::new(),
            None,
            Box::new(move |account_name| {
                let account_name = account_name.trim().to_string();
                if account_name.is_empty() {
                    app_event_tx.send(AppEvent::ModelManagerError(
                        "Account name cannot be empty.".to_string(),
                    ));
                    return;
                }
                app_event_tx.send(AppEvent::ModelManagerUi(
                    ModelManagerUiAction::PromptApiKey {
                        provider: provider_for_action.clone(),
                        account_name,
                    },
                ));
            }),
        );
        self.bottom_pane.show_view(Box::new(view));
    }

    pub(super) fn open_model_manager_api_key_prompt(
        &mut self,
        provider: ManagedProviderSettings,
        account_name: String,
    ) {
        let provider_id = provider.id;
        let app_event_tx = self.app_event_tx.clone();
        let view = CustomPromptView::new_secret(
            format!("{} API key · {}", provider.display_name, account_name),
            "Paste an API key and press Enter".to_string(),
            Some("The key is masked and stored encrypted.".to_string()),
            Box::new(move |api_key| {
                app_event_tx.send(AppEvent::SetProviderApiKey {
                    provider_id: provider_id.clone(),
                    account_name: account_name.clone(),
                    api_key: ProviderApiKey::new(api_key),
                });
            }),
        );
        self.bottom_pane.show_view(Box::new(view));
    }

    pub(super) fn open_model_manager_oauth_name_prompt(
        &mut self,
        provider: ManagedProviderSettings,
    ) {
        let provider_id = provider.id;
        let app_event_tx = self.app_event_tx.clone();
        let view = CustomPromptView::new(
            format!("{} OAuth account name", provider.display_name),
            "Enter a name for this OAuth account".to_string(),
            String::new(),
            None,
            Box::new(move |account_name| {
                let account_name = account_name.trim().to_string();
                if account_name.is_empty() {
                    app_event_tx.send(AppEvent::ModelManagerError(
                        "Account name cannot be empty.".to_string(),
                    ));
                    return;
                }
                app_event_tx.send(AppEvent::StartProviderOauth {
                    provider_id: provider_id.clone(),
                    account_name,
                });
            }),
        );
        self.bottom_pane.show_view(Box::new(view));
    }

    pub(super) fn open_model_manager_setting_prompt(
        &mut self,
        provider: ManagedProviderSettings,
        model: ManagedModelSettings,
        setting: ModelManagerSetting,
    ) {
        let (title, placeholder, initial_text) = match setting {
            ModelManagerSetting::ContextWindow => (
                "Context window",
                "Enter the normal context-window token count",
                model.context_window.to_string(),
            ),
            ModelManagerSetting::MaxContextWindow => (
                "Maximum context window",
                "Enter the provider's maximum token count",
                model.max_context_window.to_string(),
            ),
            ModelManagerSetting::AutoCompactTokenLimit => (
                "Automatic compaction limit",
                "Enter the token count that triggers compaction",
                model.auto_compact_token_limit.to_string(),
            ),
            ModelManagerSetting::BaseInstructions => (
                "Base instructions",
                "Enter the model system prompt/base instructions",
                model.base_instructions.clone(),
            ),
        };
        let context_label = Some(format!(
            "{} · {}",
            provider.display_name, model.display_name
        ));
        let app_event_tx = self.app_event_tx.clone();
        let view = CustomPromptView::new(
            title.to_string(),
            placeholder.to_string(),
            initial_text,
            context_label,
            Box::new(move |value| {
                let mut updated = model.clone();
                match setting {
                    ModelManagerSetting::ContextWindow => update_token_setting(
                        &app_event_tx,
                        &provider.id,
                        updated,
                        setting,
                        &value,
                        |model, tokens| {
                            let previous = model.context_window.max(1);
                            model.auto_compact_token_limit =
                                (model.auto_compact_token_limit as i128 * tokens as i128
                                    / previous as i128)
                                    .clamp(1, (tokens as i128 * 9 / 10).max(1))
                                    as i64;
                            model.max_context_window = model.max_context_window.max(tokens);
                            model.context_window = tokens;
                        },
                    ),
                    ModelManagerSetting::MaxContextWindow => update_token_setting(
                        &app_event_tx,
                        &provider.id,
                        updated,
                        setting,
                        &value,
                        |model, tokens| model.max_context_window = tokens,
                    ),
                    ModelManagerSetting::AutoCompactTokenLimit => update_token_setting(
                        &app_event_tx,
                        &provider.id,
                        updated,
                        setting,
                        &value,
                        |model, tokens| model.auto_compact_token_limit = tokens,
                    ),
                    ModelManagerSetting::BaseInstructions => {
                        updated.base_instructions = value;
                        send_model_update(&app_event_tx, &provider.id, updated);
                    }
                }
            }),
        );
        self.bottom_pane.show_view(Box::new(view));
    }
}

fn update_token_setting(
    app_event_tx: &AppEventSender,
    provider_id: &str,
    mut model: ManagedModelSettings,
    setting: ModelManagerSetting,
    value: &str,
    update: impl FnOnce(&mut ManagedModelSettings, i64),
) {
    match value.parse::<i64>() {
        Ok(tokens) if tokens > 0 => {
            update(&mut model, tokens);
            send_model_update(app_event_tx, provider_id, model);
        }
        _ => {
            app_event_tx.send(AppEvent::ModelManagerError(format!(
                "{} must be a positive whole number",
                setting_label(setting)
            )));
        }
    }
}

fn send_model_update(
    app_event_tx: &AppEventSender,
    provider_id: &str,
    model: ManagedModelSettings,
) {
    app_event_tx.send(AppEvent::UpdateModelManager(
        ModelManagerUpdateParams::ModelSettings {
            provider_id: provider_id.to_string(),
            model_id: model.id,
            context_window: model.context_window,
            max_context_window: model.max_context_window,
            auto_compact_token_limit: model.auto_compact_token_limit,
            base_instructions: model.base_instructions,
        },
    ));
}

fn setting_label(setting: ModelManagerSetting) -> &'static str {
    match setting {
        ModelManagerSetting::ContextWindow => "Context window",
        ModelManagerSetting::MaxContextWindow => "Maximum context window",
        ModelManagerSetting::AutoCompactTokenLimit => "Automatic compaction limit",
        ModelManagerSetting::BaseInstructions => "Base instructions",
    }
}

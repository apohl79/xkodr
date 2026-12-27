use ratatui::style::Stylize;
use ratatui::text::Line;
use xkodr_app_server_protocol::ManagedModelSettings;
use xkodr_app_server_protocol::ManagedProviderAccountKind;
use xkodr_app_server_protocol::ManagedProviderSettings;
use xkodr_app_server_protocol::ModelManagerReadResponse;
use xkodr_app_server_protocol::ModelManagerUpdateParams;

use super::AppEvent;
use super::ChatWidget;
use super::ColumnRenderable;
use super::SelectionAction;
use super::SelectionItem;
use super::SelectionViewParams;
use super::standard_popup_hint_line;
use crate::app_event::ModelManagerSetting;
use crate::app_event::ModelManagerUiAction;
use crate::render::renderable::Renderable;

const MODEL_MANAGER_LOADING_VIEW_ID: &str = "model-manager-loading";
const DEEPGRAM_CREDENTIAL_DISPLAY_NAME: &str = "Deepgram Speech API";

impl ChatWidget {
    pub fn open_model_manager_api_key_setting(&mut self) {
        self.bottom_pane
            .dismiss_view_by_id(MODEL_MANAGER_LOADING_VIEW_ID);
        self.bottom_pane.show_selection_view(SelectionViewParams {
            view_id: Some(MODEL_MANAGER_LOADING_VIEW_ID),
            footer_hint: Some(standard_popup_hint_line()),
            items: vec![SelectionItem {
                name: "Setting API key...".to_string(),
                is_disabled: true,
                ..Default::default()
            }],
            header: Self::model_manager_header(
                "Setting API key...",
                "Storing the key securely and refreshing provider settings.",
            ),
            ..Default::default()
        });
    }

    pub fn open_model_manager_loading(&mut self) -> u64 {
        self.model_manager_loading_generation =
            self.model_manager_loading_generation.wrapping_add(1);
        self.bottom_pane
            .dismiss_view_by_id(MODEL_MANAGER_LOADING_VIEW_ID);
        self.bottom_pane.show_selection_view(SelectionViewParams {
            view_id: Some(MODEL_MANAGER_LOADING_VIEW_ID),
            footer_hint: Some(standard_popup_hint_line()),
            items: vec![SelectionItem {
                name: "Loading provider settings…".to_string(),
                is_disabled: true,
                ..Default::default()
            }],
            header: Self::model_manager_header(
                "Loading Model Manager",
                "Reading provider settings and credentials.",
            ),
            ..Default::default()
        });
        self.model_manager_loading_generation
    }

    pub fn open_model_manager(&mut self, response: ModelManagerReadResponse) {
        let items = response
            .providers
            .into_iter()
            .map(|provider| {
                let action_provider = provider.clone();
                let credential_only = provider.display_name == DEEPGRAM_CREDENTIAL_DISPLAY_NAME
                    && provider.models.is_empty();
                let description = if credential_only {
                    format!("speech API · auth: {}", provider_auth_status(&provider))
                } else {
                    format!(
                        "smart: {} · fast: {} · auth: {}",
                        provider.default_model,
                        provider.fast_model,
                        provider_auth_status(&provider)
                    )
                };
                SelectionItem {
                    name: provider.display_name.clone(),
                    description: Some(description),
                    actions: vec![Box::new(move |tx| {
                        tx.send(AppEvent::ModelManagerUi(if credential_only {
                            ModelManagerUiAction::OpenAuthentication(action_provider.clone())
                        } else {
                            ModelManagerUiAction::OpenProvider(action_provider.clone())
                        }));
                    })],
                    dismiss_on_select: false,
                    ..Default::default()
                }
            })
            .collect();
        self.show_model_manager_selection(
            "Model Manager",
            "Manage provider credentials, defaults, instructions, and token limits.",
            items,
            /*is_searchable*/ false,
        );
    }

    pub fn finish_opening_model_manager(
        &mut self,
        generation: u64,
        result: Result<ModelManagerReadResponse, String>,
    ) -> bool {
        if generation != self.model_manager_loading_generation {
            return false;
        }

        if !self
            .bottom_pane
            .dismiss_active_view_if_id(MODEL_MANAGER_LOADING_VIEW_ID)
        {
            return false;
        }

        match result {
            Ok(response) => self.open_model_manager(response),
            Err(error) => self.add_error_message(format!("Failed to load model manager: {error}")),
        }
        true
    }

    pub fn handle_model_manager_ui(&mut self, action: ModelManagerUiAction) {
        match action {
            ModelManagerUiAction::OpenProvider(provider) => {
                self.open_model_manager_provider(provider)
            }
            ModelManagerUiAction::OpenAuthentication(provider) => {
                self.open_model_manager_authentication(provider)
            }
            ModelManagerUiAction::PromptApiKeyName(provider) => {
                self.open_model_manager_api_key_name_prompt(provider)
            }
            ModelManagerUiAction::PromptApiKey {
                provider,
                account_name,
            } => self.open_model_manager_api_key_prompt(provider, account_name),
            ModelManagerUiAction::PromptOauthName(provider) => {
                self.open_model_manager_oauth_name_prompt(provider)
            }
            ModelManagerUiAction::OpenSmartModel(provider) => {
                self.open_model_manager_model_default(provider, ModelDefaultKind::Smart)
            }
            ModelManagerUiAction::OpenFastModel(provider) => {
                self.open_model_manager_model_default(provider, ModelDefaultKind::Fast)
            }
            ModelManagerUiAction::OpenReasoning(provider) => {
                self.open_model_manager_reasoning(provider)
            }
            ModelManagerUiAction::OpenModels(provider) => self.open_model_manager_models(provider),
            ModelManagerUiAction::OpenModel { provider, model } => {
                self.open_model_manager_model(provider, model)
            }
            ModelManagerUiAction::PromptModelSetting {
                provider,
                model,
                setting,
            } => self.open_model_manager_setting_prompt(provider, model, setting),
        }
    }

    fn open_model_manager_provider(&mut self, provider: ManagedProviderSettings) {
        let items = vec![
            navigation_item(
                "Authentication",
                format!("Current: {}", provider_auth_status(&provider)),
                ModelManagerUiAction::OpenAuthentication(provider.clone()),
            ),
            navigation_item(
                "Default smart model",
                provider.default_model.clone(),
                ModelManagerUiAction::OpenSmartModel(provider.clone()),
            ),
            navigation_item(
                "Default fast model",
                provider.fast_model.clone(),
                ModelManagerUiAction::OpenFastModel(provider.clone()),
            ),
            navigation_item(
                "Default reasoning effort",
                provider.default_reasoning_effort.to_string(),
                ModelManagerUiAction::OpenReasoning(provider.clone()),
            ),
            navigation_item(
                "Model settings",
                format!("{} configured models", provider.models.len()),
                ModelManagerUiAction::OpenModels(provider.clone()),
            ),
        ];
        self.show_model_manager_selection(
            &provider.display_name,
            "Choose what to configure.",
            items,
            /*is_searchable*/ false,
        );
    }

    fn open_model_manager_authentication(&mut self, provider: ManagedProviderSettings) {
        let mut items = Vec::new();
        for account in &provider.accounts {
            let provider_id = provider.id.clone();
            let account_id = account.id.clone();
            let kind = account.kind;
            items.push(SelectionItem {
                name: if account.active {
                    format!("{} · active", account.name)
                } else {
                    account.name.clone()
                },
                description: Some(format!("{} account", account_kind_label(kind))),
                is_current: account.active,
                actions: vec![Box::new(move |tx| {
                    tx.send(AppEvent::SelectProviderAccount {
                        provider_id: provider_id.clone(),
                        account_id: account_id.clone(),
                        kind,
                    });
                })],
                dismiss_on_select: false,
                ..Default::default()
            });
            let provider_id = provider.id.clone();
            let account_id = account.id.clone();
            let kind = account.kind;
            let cannot_delete_active = account.active && provider.accounts.len() > 1;
            items.push(SelectionItem {
                name: format!("Remove {}", account.name),
                description: Some(if cannot_delete_active {
                    "Switch to another account before removing this one.".to_string()
                } else {
                    format!("Delete this {} account.", account_kind_label(kind))
                }),
                is_disabled: cannot_delete_active,
                actions: if cannot_delete_active {
                    Vec::new()
                } else {
                    vec![Box::new(move |tx| {
                        tx.send(AppEvent::DeleteProviderAccount {
                            provider_id: provider_id.clone(),
                            account_id: account_id.clone(),
                            kind,
                        });
                    })]
                },
                dismiss_on_select: false,
                ..Default::default()
            });
        }

        let prompt_provider = provider.clone();
        items.push(SelectionItem {
            name: "Add API key account".to_string(),
            description: Some(
                "Store another named key without replacing existing accounts.".to_string(),
            ),
            actions: vec![Box::new(move |tx| {
                tx.send(AppEvent::ModelManagerUi(
                    ModelManagerUiAction::PromptApiKeyName(prompt_provider.clone()),
                ));
            })],
            dismiss_on_select: false,
            ..Default::default()
        });

        if provider.oauth_supported {
            let prompt_provider = provider.clone();
            items.push(SelectionItem {
                name: "Add OAuth account".to_string(),
                description: Some("Sign in to another named account in your browser.".to_string()),
                actions: vec![Box::new(move |tx| {
                    tx.send(AppEvent::ModelManagerUi(
                        ModelManagerUiAction::PromptOauthName(prompt_provider.clone()),
                    ));
                })],
                dismiss_on_select: false,
                ..Default::default()
            });
        }

        self.show_model_manager_selection(
            &format!("{} Authentication", provider.display_name),
            &format!(
                "{} saved account(s) · active: {}",
                provider.accounts.len(),
                provider
                    .accounts
                    .iter()
                    .find(|account| account.active)
                    .map(|account| account.name.as_str())
                    .unwrap_or("none")
            ),
            items,
            /*is_searchable*/ false,
        );
    }

    fn open_model_manager_model_default(
        &mut self,
        provider: ManagedProviderSettings,
        kind: ModelDefaultKind,
    ) {
        let current = match kind {
            ModelDefaultKind::Smart => &provider.default_model,
            ModelDefaultKind::Fast => &provider.fast_model,
        };
        let items = provider
            .models
            .iter()
            .map(|model| {
                let mut updated = provider.clone();
                match kind {
                    ModelDefaultKind::Smart => {
                        updated.default_model.clone_from(&model.id);
                        if !model
                            .supported_reasoning_efforts
                            .contains(&updated.default_reasoning_effort)
                            && let Some(effort) = model.supported_reasoning_efforts.first()
                        {
                            updated.default_reasoning_effort.clone_from(effort);
                        }
                    }
                    ModelDefaultKind::Fast => updated.fast_model.clone_from(&model.id),
                }
                SelectionItem {
                    name: model.display_name.clone(),
                    description: Some(model.id.clone()),
                    search_value: Some(format!("{} {}", model.display_name, model.id)),
                    is_current: model.id == *current,
                    actions: vec![provider_update_action(updated)],
                    dismiss_on_select: false,
                    ..Default::default()
                }
            })
            .collect();
        let title = match kind {
            ModelDefaultKind::Smart => "Default Smart Model",
            ModelDefaultKind::Fast => "Default Fast Model",
        };
        self.show_model_manager_selection(
            title,
            &format!("Provider: {}", provider.display_name),
            items,
            /*is_searchable*/ true,
        );
    }

    fn open_model_manager_reasoning(&mut self, provider: ManagedProviderSettings) {
        let mut efforts = provider
            .models
            .iter()
            .find(|model| model.id == provider.default_model)
            .map(|model| model.supported_reasoning_efforts.clone())
            .unwrap_or_default();
        efforts.sort_by_key(reasoning_rank);
        efforts.dedup();

        let items = efforts
            .into_iter()
            .map(|effort| {
                let mut updated = provider.clone();
                updated.default_reasoning_effort = effort.clone();
                SelectionItem {
                    name: effort.to_string(),
                    is_current: effort == provider.default_reasoning_effort,
                    actions: vec![provider_update_action(updated)],
                    dismiss_on_select: false,
                    ..Default::default()
                }
            })
            .collect();
        self.show_model_manager_selection(
            "Default Reasoning Effort",
            &format!("Provider: {}", provider.display_name),
            items,
            /*is_searchable*/ false,
        );
    }

    fn open_model_manager_models(&mut self, provider: ManagedProviderSettings) {
        let items = provider
            .models
            .iter()
            .map(|model| {
                let action_provider = provider.clone();
                let action_model = model.clone();
                SelectionItem {
                    name: model.display_name.clone(),
                    description: Some(format!(
                        "{} · context {} · compact {}",
                        model.id, model.context_window, model.auto_compact_token_limit
                    )),
                    search_value: Some(format!("{} {}", model.display_name, model.id)),
                    actions: vec![Box::new(move |tx| {
                        tx.send(AppEvent::ModelManagerUi(ModelManagerUiAction::OpenModel {
                            provider: action_provider.clone(),
                            model: action_model.clone(),
                        }));
                    })],
                    dismiss_on_select: false,
                    ..Default::default()
                }
            })
            .collect();
        self.show_model_manager_selection(
            &format!("{} Models", provider.display_name),
            "Edit model instructions and context limits.",
            items,
            /*is_searchable*/ true,
        );
    }

    fn open_model_manager_model(
        &mut self,
        provider: ManagedProviderSettings,
        model: ManagedModelSettings,
    ) {
        let items = vec![
            model_setting_item(
                "Context window",
                model.context_window.to_string(),
                &provider,
                &model,
                ModelManagerSetting::ContextWindow,
            ),
            model_setting_item(
                "Maximum context window",
                model.max_context_window.to_string(),
                &provider,
                &model,
                ModelManagerSetting::MaxContextWindow,
            ),
            model_setting_item(
                "Automatic compaction limit",
                model.auto_compact_token_limit.to_string(),
                &provider,
                &model,
                ModelManagerSetting::AutoCompactTokenLimit,
            ),
            model_setting_item(
                "Base instructions",
                format!("{} characters", model.base_instructions.chars().count()),
                &provider,
                &model,
                ModelManagerSetting::BaseInstructions,
            ),
        ];
        self.show_model_manager_selection(
            &model.display_name,
            &format!("{} · {}", provider.display_name, model.id),
            items,
            /*is_searchable*/ false,
        );
    }

    fn show_model_manager_selection(
        &mut self,
        title: &str,
        subtitle: &str,
        items: Vec<SelectionItem>,
        is_searchable: bool,
    ) {
        self.bottom_pane.show_selection_view(SelectionViewParams {
            footer_hint: Some(standard_popup_hint_line()),
            items,
            is_searchable,
            search_placeholder: is_searchable.then(|| "Search models".to_string()),
            header: Self::model_manager_header(title, subtitle),
            ..Default::default()
        });
    }

    fn model_manager_header(title: &str, subtitle: &str) -> Box<dyn Renderable> {
        let mut header = ColumnRenderable::new();
        header.push(Line::from(title.to_string().bold()));
        header.push(Line::from(subtitle.to_string().dim()));
        Box::new(header)
    }
}

#[derive(Clone, Copy)]
enum ModelDefaultKind {
    Smart,
    Fast,
}

fn navigation_item(name: &str, description: String, action: ModelManagerUiAction) -> SelectionItem {
    SelectionItem {
        name: name.to_string(),
        description: Some(description),
        actions: vec![Box::new(move |tx| {
            tx.send(AppEvent::ModelManagerUi(action.clone()));
        })],
        dismiss_on_select: false,
        ..Default::default()
    }
}

fn account_kind_label(kind: ManagedProviderAccountKind) -> &'static str {
    match kind {
        ManagedProviderAccountKind::ApiKey => "API key",
        ManagedProviderAccountKind::Oauth => "OAuth",
    }
}

fn provider_update_action(provider: ManagedProviderSettings) -> SelectionAction {
    Box::new(move |tx| {
        tx.send(AppEvent::UpdateModelManager(provider_update(&provider)));
    })
}

fn provider_update(provider: &ManagedProviderSettings) -> ModelManagerUpdateParams {
    ModelManagerUpdateParams::ProviderDefaults {
        provider_id: provider.id.clone(),
        default_model: provider.default_model.clone(),
        fast_model: provider.fast_model.clone(),
        default_reasoning_effort: provider.default_reasoning_effort.clone(),
    }
}

fn model_setting_item(
    name: &str,
    description: String,
    provider: &ManagedProviderSettings,
    model: &ManagedModelSettings,
    setting: ModelManagerSetting,
) -> SelectionItem {
    let provider = provider.clone();
    let model = model.clone();
    SelectionItem {
        name: name.to_string(),
        description: Some(description),
        actions: vec![Box::new(move |tx| {
            tx.send(AppEvent::ModelManagerUi(
                ModelManagerUiAction::PromptModelSetting {
                    provider: provider.clone(),
                    model: model.clone(),
                    setting,
                },
            ));
        })],
        dismiss_on_select: false,
        ..Default::default()
    }
}

fn provider_auth_status(provider: &ManagedProviderSettings) -> &'static str {
    match (provider.api_key_configured, provider.oauth_configured) {
        (true, true) => "API key + OAuth",
        (true, false) => "API key",
        (false, true) => "OAuth",
        (false, false) => "not configured",
    }
}

fn reasoning_rank(effort: &xkodr_protocol::openai_models::ReasoningEffort) -> usize {
    use xkodr_protocol::openai_models::ReasoningEffort;

    match effort {
        ReasoningEffort::None => 0,
        ReasoningEffort::Minimal => 1,
        ReasoningEffort::Low => 2,
        ReasoningEffort::Medium => 3,
        ReasoningEffort::High => 4,
        ReasoningEffort::XHigh => 5,
        ReasoningEffort::Max => 6,
        ReasoningEffort::Ultra => 7,
        ReasoningEffort::Custom(_) => 8,
    }
}

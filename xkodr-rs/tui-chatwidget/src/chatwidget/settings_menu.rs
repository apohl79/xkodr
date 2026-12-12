use super::*;
use xkodr_features::TokenUsageOptimizerLevel;

const SETTINGS_COMMANDS: &[SlashCommand] = &[
    SlashCommand::ModelManager,
    SlashCommand::ModelRouter,
    SlashCommand::ProviderBudget,
    SlashCommand::Skills,
    SlashCommand::Hooks,
    SlashCommand::Permissions,
    SlashCommand::Keymap,
    SlashCommand::Plugins,
    SlashCommand::Mcp,
    SlashCommand::Title,
    SlashCommand::ToolRendering,
];

impl ChatWidget {
    pub(super) fn open_settings_menu(&mut self) {
        let plugins_enabled = self.config.features.enabled(Feature::Plugins);
        let mut items = SETTINGS_COMMANDS
            .iter()
            .copied()
            .filter(|command| plugins_enabled || *command != SlashCommand::Plugins)
            .map(|command| SelectionItem {
                name: command.command().to_string(),
                description: Some(command.description().to_string()),
                actions: vec![Box::new(move |tx| {
                    tx.send(AppEvent::RunSettingsCommand(command.command().to_string()));
                })],
                dismiss_on_select: true,
                ..Default::default()
            })
            .collect::<Vec<_>>();

        let optimizer_enabled = self.config.features.enabled(Feature::TokenUsageOptimizer);
        items.push(SelectionItem {
            name: format!(
                "token-usage-optimizer: {}",
                if optimizer_enabled { "on" } else { "off" }
            ),
            description: Some("Toggle token usage optimization.".to_string()),
            actions: vec![Box::new(move |tx| {
                tx.send(AppEvent::UpdateFeatureFlags {
                    updates: vec![(Feature::TokenUsageOptimizer, !optimizer_enabled)],
                });
            })],
            dismiss_on_select: true,
            ..Default::default()
        });

        let optimizer_level = self.config.token_usage_optimizer.level;
        items.extend(
            [
                (TokenUsageOptimizerLevel::Conservative, "conservative"),
                (TokenUsageOptimizerLevel::Balanced, "balanced"),
                (TokenUsageOptimizerLevel::Aggressive, "aggressive"),
            ]
            .into_iter()
            .map(|(level, level_name)| SelectionItem {
                name: format!(
                    "Token optimizer level: {level_name}{}",
                    if optimizer_level == level {
                        " (current)"
                    } else {
                        ""
                    }
                ),
                description: None,
                actions: vec![Box::new(move |tx| {
                    tx.send(AppEvent::UpdateTokenUsageOptimizerLevel {
                        level: level_name.to_string(),
                    });
                })],
                dismiss_on_select: true,
                ..Default::default()
            }),
        );

        let prevent_idle_sleep = self.config.features.enabled(Feature::PreventIdleSleep);
        items.push(SelectionItem {
            name: format!(
                "Prevent idle sleep: {}",
                if prevent_idle_sleep { "on" } else { "off" }
            ),
            description: Some("Keep the system awake while Xkodr is running.".to_string()),
            actions: vec![Box::new(move |tx| {
                tx.send(AppEvent::UpdateFeatureFlags {
                    updates: vec![(Feature::PreventIdleSleep, !prevent_idle_sleep)],
                });
            })],
            dismiss_on_select: true,
            ..Default::default()
        });

        self.bottom_pane.show_selection_view(SelectionViewParams {
            title: Some("Settings".to_string()),
            subtitle: Some("Choose a setting to configure.".to_string()),
            footer_hint: Some(standard_popup_hint_line()),
            items,
            ..Default::default()
        });
    }

    pub fn dispatch_settings_command(&mut self, command: &str) {
        let Ok(command) = command.parse::<SlashCommand>() else {
            return;
        };
        let plugins_blocked =
            command == SlashCommand::Plugins && !self.config.features.enabled(Feature::Plugins);
        if SETTINGS_COMMANDS.contains(&command) && !plugins_blocked {
            self.dispatch_command(command);
        }
    }
}

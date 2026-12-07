mod app_command {
    pub use xkodr_tui_events::AppCommand;
}

mod app_event {
    pub use xkodr_tui_events::*;
}

mod app_event_sender {
    pub use xkodr_tui_events::AppEventSender;
}

mod app_server_approval_conversions {
    pub use xkodr_tui_events::approval_conversions::*;
}

mod approval_events {
    pub use xkodr_tui_events::approval_events::*;
}

mod bottom_pane {
    pub use xkodr_tui_bottom_pane::*;
}

mod branch_summary {
    pub use xkodr_tui_workspace::branch_summary::*;
}

mod city_lights {
    pub use xkodr_tui_render::city_lights::*;
}

mod clipboard_copy {
    pub use xkodr_tui_platform::clipboard::*;
}

mod clipboard_paste {
    pub use xkodr_tui_input::clipboard_paste::*;
}

mod collaboration_modes {
    pub use xkodr_tui_settings::collaboration_modes::*;
}

mod debug_config {
    pub use xkodr_tui_debug::new_debug_config_output;
}

mod diff_model {
    pub use xkodr_tui_render::diff_model::*;
}

mod diff_render {
    pub use xkodr_tui_render::diff_render::*;
}

mod exec_cell {
    pub use xkodr_tui_transcript::exec_cell::*;
}

mod exec_command {
    pub use xkodr_tui_transcript::exec_command::*;
}

mod get_git_diff {
    pub use xkodr_tui_workspace::get_git_diff::*;
}

mod git_action_directives {
    pub use xkodr_tui_transcript::git_action_directives::*;
}

mod goal_display {
    pub use xkodr_tui_status::goal_display::*;
}

mod goal_files {
    pub use xkodr_tui_events::GoalDraft;
}

mod history_cell {
    pub use xkodr_tui_transcript::history_cell::*;
}

mod hooks_rpc {
    pub use xkodr_tui_hooks::rpc::*;
}

mod ide_context {
    pub use xkodr_tui_workspace::ide_context::*;
}

mod inline_visualization {
    pub use xkodr_tui_transcript::inline_visualization::*;
}

mod key_hint {
    pub use xkodr_tui_input::key_hint::*;
}

mod keymap {
    pub use xkodr_tui_input::keymap::*;
}

mod keymap_setup {
    pub use xkodr_tui_settings::keymap_setup::*;
}

mod legacy_core {
    pub use xkodr_app_server_client::legacy_core::*;
}

mod mention_codec {
    pub use xkodr_tui_input::mention_codec::*;
}

mod model_catalog {
    pub use xkodr_tui_settings::model_catalog::ModelCatalog;
}

mod motion {
    pub use xkodr_tui_transcript::motion::*;
}

mod multi_agents {
    pub use xkodr_tui_agents::*;
}

mod render {
    pub use xkodr_tui_render::render::*;
}

mod service_tier_resolution {
    pub use xkodr_tui_settings::service_tier_resolution::*;
}

mod session_log {
    pub use xkodr_tui_events::log_outbound_op;
}

mod session_state {
    pub use xkodr_tui_transcript::session_state::*;
}

mod skills_helpers {
    pub use xkodr_tui_completion::skills_helpers::*;
}

mod slash_command {
    pub use xkodr_tui_completion::slash_command::*;
}

mod status {
    pub use xkodr_tui_status::status::*;
}

mod status_indicator_widget {
    pub use xkodr_tui_status::status_indicator_widget::*;
}

mod status_line_command {
    pub use xkodr_tui_status::status_line_command::*;
}

mod streaming {
    pub use xkodr_tui_transcript::streaming::*;
}

mod terminal_hyperlinks {
    pub use xkodr_tui_render::terminal_hyperlinks::*;
}

mod terminal_title {
    pub use xkodr_tui_platform::terminal_title::*;
}

#[cfg(any(test, feature = "test-support"))]
mod test_support {
    pub use xkodr_tui_test_support::*;
}

mod text_formatting {
    pub use xkodr_tui_transcript::text_formatting::*;
}

mod theme_picker {
    pub use xkodr_tui_settings::theme_picker::*;
}

mod token_usage {
    pub use xkodr_tui_status::token_usage::*;
}

mod version {
    pub use xkodr_tui_transcript::version::*;
}

mod width {
    pub use xkodr_tui_transcript::width::*;
}

mod workspace_command {
    pub use xkodr_tui_workspace::workspace_command::*;
}

mod chatwidget;

pub use chatwidget::*;

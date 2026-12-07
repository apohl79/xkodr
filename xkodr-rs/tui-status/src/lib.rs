//! Status models and rendering shared by Xkodr TUI orchestration.

#![deny(clippy::print_stdout, clippy::print_stderr)]
#![deny(clippy::disallowed_methods)]

pub use xkodr_tui_input::key_hint;
pub use xkodr_tui_render::city_lights;
pub use xkodr_tui_render::render;
pub use xkodr_tui_render::terminal_hyperlinks;
pub use xkodr_tui_render::wrapping;
pub use xkodr_tui_transcript::exec_command;
pub use xkodr_tui_transcript::history_cell;
pub use xkodr_tui_transcript::line_truncation;
pub use xkodr_tui_transcript::motion;
pub use xkodr_tui_transcript::text_formatting;
pub use xkodr_tui_transcript::version;

pub mod app_event {
    pub use xkodr_tui_events::AppEvent;
}

pub mod app_event_sender {
    pub use xkodr_tui_events::AppEventSender;
}

pub mod legacy_core {
    pub use xkodr_core_config::config;
}

pub mod tui {
    pub use xkodr_tui_frame::FrameRequester;
}

pub mod goal_display;
pub mod rate_limit_labels;
pub mod status;
pub mod status_indicator_widget;
pub mod status_line_command;
pub mod token_usage;

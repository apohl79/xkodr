//! Interactive modal and selection overlays for the Xkodr TUI.

#![deny(clippy::print_stdout, clippy::print_stderr)]
#![deny(clippy::disallowed_methods)]

pub use xkodr_tui_completion::skills_helpers;
pub use xkodr_tui_input::clipboard_paste;
pub use xkodr_tui_input::key_hint;
pub use xkodr_tui_input::keymap;
pub use xkodr_tui_render::city_lights;
pub use xkodr_tui_render::color;
pub use xkodr_tui_render::diff_model;
pub use xkodr_tui_render::render;
pub use xkodr_tui_render::style;
pub use xkodr_tui_render::terminal_hyperlinks;
pub use xkodr_tui_render::terminal_palette;
pub use xkodr_tui_render::wrapping;
pub use xkodr_tui_transcript::exec_cell;
pub use xkodr_tui_transcript::exec_command;
pub use xkodr_tui_transcript::history_cell;
pub use xkodr_tui_transcript::inline_visualization;
pub use xkodr_tui_transcript::line_truncation;
pub use xkodr_tui_transcript::text_formatting;
pub use xkodr_tui_transcript::ui_consts;

pub mod app {
    pub mod app_server_requests {
        pub use xkodr_tui_events::ResolvedAppServerRequest;
    }
}

pub mod app_command {
    pub use xkodr_tui_events::AppCommand;
}

pub mod app_event {
    pub use xkodr_tui_events::*;
}

pub mod app_event_sender {
    pub use xkodr_tui_events::AppEventSender;
}

pub mod app_server_approval_conversions {
    pub use xkodr_tui_events::approval_conversions::*;
}

pub mod tui {
    pub use xkodr_tui_frame::FrameRequester;
}

pub mod bottom_pane;
pub mod pager_overlay;

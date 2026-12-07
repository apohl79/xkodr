//! Prompt composition, history, and footer rendering for the Xkodr TUI.

#![deny(clippy::print_stdout, clippy::print_stderr)]
#![deny(clippy::disallowed_methods)]

pub use xkodr_tui_input::clipboard_paste;
pub use xkodr_tui_input::key_hint;
pub use xkodr_tui_input::keymap;
pub use xkodr_tui_input::mention_codec;
pub use xkodr_tui_render::city_lights;
pub use xkodr_tui_render::color;
pub use xkodr_tui_render::render;
pub use xkodr_tui_render::style;
pub use xkodr_tui_render::terminal_palette;
pub use xkodr_tui_render::wrapping;
pub use xkodr_tui_transcript::history_cell;
pub use xkodr_tui_transcript::line_truncation;
pub use xkodr_tui_transcript::text_formatting;
pub use xkodr_tui_transcript::ui_consts;

pub use xkodr_tui_completion::skills_helpers;
pub use xkodr_tui_completion::slash_command;

pub mod app_event {
    pub use xkodr_tui_events::*;
}

pub mod app_event_sender {
    pub use xkodr_tui_events::AppEventSender;
}

pub mod onboarding {
    pub use xkodr_tui_render::terminal_hyperlinks::mark_underlined_hyperlink;
}

pub mod status {
    pub use xkodr_tui_transcript::text_formatting::format_tokens_compact;
}

pub mod status_indicator_widget {
    pub use xkodr_tui_transcript::text_formatting::fmt_elapsed_compact;
}

pub mod tui {
    pub use xkodr_tui_frame::FrameRequester;
}

pub mod bottom_pane;

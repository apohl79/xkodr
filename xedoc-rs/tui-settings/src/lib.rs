//! User-configurable terminal UI settings and their selection flows.

#![deny(clippy::print_stdout, clippy::print_stderr)]

pub mod collaboration_modes;
pub mod keymap_setup;
pub mod model_catalog;
pub mod service_tier_resolution;
pub mod theme_picker;

mod app_event {
    pub use xkodr_tui_events::*;
}

mod app_event_sender {
    pub use xkodr_tui_events::AppEventSender;
}

mod bottom_pane {
    pub use xkodr_tui_bottom_pane::*;
}

use xkodr_tui_input::key_hint;
use xkodr_tui_input::keymap;
use xkodr_tui_render::city_lights;
use xkodr_tui_render::diff_render;
use xkodr_tui_render::render;
use xkodr_tui_render::style;
use xkodr_tui_status::status;

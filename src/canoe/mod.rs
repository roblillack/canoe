//! Canoe - River Window Manager core modules

mod app_info;
mod context;
mod desktop;
mod edge_resistance;
mod font;
mod geometry;
mod irix;
mod menu;
mod motif;
mod output;
mod render;
pub mod scale;
mod seat;
mod shadow;
pub mod share_picker;
mod shield;
pub mod surface;
pub mod titlebar;
mod tooltip;
pub mod window;

pub use app_info::app_name;
pub use context::Context;
pub use desktop::{
    desktop_input_area, regular_weight_font_query, ClientIcon, DesktopSurface, IconTheme,
    CLIENT_ICON_MAX_EDGE, ICON_SIZE,
};
pub use geometry::{Rect, Span};
pub use menu::{IconMenuEntry, MenuItem, MenuMark, MenuTheme, WindowMenu};
pub use output::{Output, OutputId};
pub use seat::{PointerTarget, Seat, SeatId, DOUBLE_CLICK};
pub use shadow::WindowShadow;
pub use shield::ShieldSurface;
pub use titlebar::Titlebar;
pub use tooltip::IconTooltip;
pub use window::{Window, WindowEvent, WindowId};

/// Window menu interaction modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowMenuMode {
    Pointer,
    AltTab,
}

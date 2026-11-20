//! Titlebar rendering for windows

use super::font;
use super::geometry::Rect;
use super::render::{ColorGlyphs, Renderer};
use super::scale::{FractionalSurface, Origin, Scale};
use super::surface::{Decoration, PixelPool, Region, Surface};
use crate::config::{TitleAlign, UiConfig, UiStyle};
use resvg::{tiny_skia, usvg};
use smithay::utils::{Buffer, Rectangle};

/// The win3x style's line between the titlebar and the window's content, in
/// logical pixels. It is the titlebar's bottom row, so it never covers
/// content.
const SEPARATOR_HEIGHT: i32 = 1;

/// Titlebar height in logical pixels: the bar holding the buttons and the
/// title, and the separator line below it.
pub fn titlebar_height(ui: &UiConfig) -> i32 {
    bar_height(ui) + separator_height(ui)
}

/// The bar's height in logical pixels. Win3x: `0.8·font_size` rounded,
/// doubled plus one so the bar always has a center row. Motif: a line of
/// text and two pixels above and below it, as mwm's, whose bevels take one
/// of them. IRIX: as 4Dwm's, three more for its deeper bevels and the line
/// under the titlebar.
fn bar_height(ui: &UiConfig) -> i32 {
    let text = (1.2 * ui.font_size).round() as i32;
    match ui.style {
        UiStyle::Win3x => {
            let base = (0.8 * ui.font_size).round() as i32;
            (base * 2 + 1).max(1)
        }
        UiStyle::Motif => (text + 4).max(1),
        UiStyle::Irix => (text + 7).max(IRIX_TITLE_RULE + 1),
    }
}

/// The separator line's height in logical pixels: mwm's gadgets sit right
/// on the content's sunken edge, without one, and 4Dwm draws its line in
/// the bar.
fn separator_height(ui: &UiConfig) -> i32 {
    match ui.style {
        UiStyle::Win3x => SEPARATOR_HEIGHT,
        UiStyle::Motif | UiStyle::Irix => 0,
    }
}

/// The height of the titlebar's (square) buttons, in logical pixels: all of
/// the bar, but for the line 4Dwm draws under them.
fn button_size(ui: &UiConfig) -> i32 {
    match ui.style {
        UiStyle::Win3x | UiStyle::Motif => bar_height(ui),
        UiStyle::Irix => bar_height(ui) - IRIX_TITLE_RULE,
    }
}

/// The gap between the titlebar's buttons, in logical pixels: mwm's and
/// 4Dwm's sit right next to each other.
fn button_gap(ui: &UiConfig) -> i32 {
    match ui.style {
        UiStyle::Win3x => BUTTON_GAP,
        UiStyle::Motif | UiStyle::Irix => 0,
    }
}

/// How far from a corner the frame resizes in both directions, in logical
/// pixels along each edge. mwm and 4Dwm cut handles into the frame that
/// reach as far as the titlebar buttons.
pub fn resize_corner(ui: &UiConfig) -> i32 {
    match ui.style {
        UiStyle::Win3x => ui.border_width,
        UiStyle::Motif | UiStyle::Irix => ui.border_width + bar_height(ui),
    }
}

/// Button background color (pressed left edge)
const BUTTON_BG_PRESSED_LEFT: u32 = 0xA0A0A0FF;

/// The fixed-size frame's outline, in logical pixels.
const BORDER_OUTER: i32 = 1;

/// The Motif style's fixed-size frame: a raised edge, a pixel of the frame's
/// color and a sunken one, without resize handles.
const MOTIF_BORDER_FIXED: i32 = 3;

/// The black line between the IRIX style's titlebar and the content, in
/// logical pixels.
pub(super) const IRIX_TITLE_RULE: i32 = 1;

/// The gap between the minimize and maximize buttons, in logical pixels.
const BUTTON_GAP: i32 = 1;

const ICON_CLOSE_SVG: &str = include_str!("../../assets/icons/close.svg");
const ICON_MINIMIZE_SVG: &str = include_str!("../../assets/icons/minimize.svg");
const ICON_MAXIMIZE_SVG: &str = include_str!("../../assets/icons/maximize.svg");
const ICON_UNMAXIMIZE_SVG: &str = include_str!("../../assets/icons/unmaximize.svg");

pub(super) struct BaseFrameParams<'a> {
    pub(super) ui: &'a UiConfig,
    pub(super) is_active: bool,
    pub(super) rects: &'a FrameRects,
    pub(super) scale: Scale,
    pub(super) show_minimize: bool,
    pub(super) show_maximize: bool,
    pub(super) frame_style: FrameStyle,
}

/// Everything a frame is painted from: the base frame, and the buttons and
/// title drawn over it.
pub(super) struct FramePaint<'a> {
    pub(super) base: BaseFrameParams<'a>,
    pub(super) title: Option<&'a str>,
    pub(super) is_maximized: bool,
    pub(super) hovered_button: Option<TitlebarButton>,
    pub(super) left_down: bool,
    titlebar_height: i32,
    button_size: i32,
    icon_size: i32,
    bevel: (i32, i32),
    /// The button icons, once they could be rendered; glyphs are drawn
    /// in their place until then.
    icons: Option<&'a IconCache>,
    buttons: Option<&'a ButtonCache>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ButtonCacheKey {
    size_px: i32,
    bevel: (i32, i32),
    button_bg: u32,
    button_highlight: u32,
    button_shadow: u32,
}

#[derive(Clone, Debug)]
struct ButtonCache {
    key: ButtonCacheKey,
    close_normal: Vec<u8>,
    close_pressed: Vec<u8>,
    hide_normal: Vec<u8>,
    hide_pressed: Vec<u8>,
    maximize_normal: Vec<u8>,
    maximize_pressed: Vec<u8>,
}

/// How a frame's edges are rounded to device pixels.
///
/// At a fractional scale a frame can't have both a constant size in device
/// pixels and every edge on its logical position: 30 logical pixels at 1.25
/// are 37 or 38 device pixels, depending on where they start. Something has to
/// give a pixel, and which is better depends on whether the window moves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FrameFit {
    /// Every edge on its logical position, so the frame meets the screen edges
    /// and its tiled neighbours exactly. The border and titlebar take the odd
    /// pixel, so they'd change size by one as the window moved — which a
    /// tiled window doesn't.
    Tiled,
    /// The border and titlebar are a fixed number of device pixels, measured
    /// out from the client's content, so nothing in the frame changes size as
    /// the window moves. The rounding goes to the outer edge instead, which
    /// sits up to one device pixel inside its logical position.
    #[default]
    Floating,
}

/// A frame's parts in device pixels, from the output's origin.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeviceFrame {
    /// The frame's painted outer edge.
    pub outer: Rect,
    /// Inside the border: titlebar and content.
    pub inside: Rect,
    /// The titlebar strip's height; the content is the rest of `inside`.
    pub title_height: i32,
}

impl DeviceFrame {
    /// The frame whose corner sits at logical `origin` on the output, around
    /// content `content_width`×`content_height` logical pixels. The content
    /// cut-out always covers exactly the device pixels the compositor draws
    /// the client's content into (see [`Scale::edge`]), and the frame never
    /// reaches outside its logical box, so it fits the decoration surface.
    pub fn new(
        scale: &Scale,
        fit: FrameFit,
        origin: Origin,
        border_width: i32,
        titlebar_height: i32,
        content_width: i32,
        content_height: i32,
    ) -> Self {
        let at = |logical: i32| scale.position(logical);
        let content_x = origin.x + border_width;
        let content_y = origin.y + border_width + titlebar_height;
        let (left, right) = (at(content_x), at(content_x + content_width));
        let content_bottom = at(content_y + content_height);
        let (outer, inside_top, title_height) = match fit {
            FrameFit::Tiled => {
                let top = at(origin.y + border_width);
                let outer = Rect::from_edges(
                    at(origin.x),
                    at(origin.y),
                    at(content_x + content_width + border_width),
                    at(content_y + content_height + border_width),
                );
                (outer, top, at(content_y) - top)
            }
            FrameFit::Floating => {
                // Rounded down: the content edge lands at least this far in
                // from the logical edge wherever the window sits, so the frame
                // never pokes outside its surface.
                let border = scale.px_floor(border_width);
                let title_height = scale.px_floor(border_width + titlebar_height) - border;
                let top = at(content_y) - title_height;
                let outer = Rect::from_edges(
                    left - border,
                    top - border,
                    right + border,
                    content_bottom + border,
                );
                (outer, top, title_height)
            }
        };
        let inside = Rect::from_edges(left, inside_top, right, content_bottom);
        Self {
            outer,
            inside,
            title_height: title_height.clamp(0, inside.height),
        }
    }
}

/// Where the frame's parts land in the buffer, in device pixels: a
/// [`DeviceFrame`] seen from the decoration surface's corner.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct FrameRects {
    /// The painted frame; transparent outside.
    pub(super) outer: Rect,
    /// Inside the border: titlebar and content.
    pub(super) inside: Rect,
    /// The bar holding the buttons and the title.
    pub(super) titlebar: Rect,
    /// The line between the bar and the content.
    pub(super) separator: Rect,
    /// The transparent content cut-out.
    pub(super) content: Rect,
}

impl FrameRects {
    /// The frame of a surface whose corner sits at `origin`, with a separator
    /// line at the titlebar's bottom unless `separator_height` is 0.
    #[allow(clippy::too_many_arguments)]
    fn new(
        scale: &Scale,
        fit: FrameFit,
        origin: Origin,
        border_width: i32,
        titlebar_height: i32,
        separator_height: i32,
        content_width: i32,
        content_height: i32,
    ) -> Self {
        let frame = DeviceFrame::new(
            scale,
            fit,
            origin,
            border_width,
            titlebar_height,
            content_width,
            content_height,
        );
        let (dx, dy) = (scale.position(origin.x), scale.position(origin.y));
        let inside = frame.inside.translate(-dx, -dy);
        // The separator takes the titlebar strip's last rows, a line thick
        // however the strip rounds.
        let separator = if separator_height > 0 {
            scale.line()
        } else {
            0
        };
        let separator = separator.min(frame.title_height);
        let bar = frame.title_height - separator;
        Self {
            outer: frame.outer.translate(-dx, -dy),
            inside,
            titlebar: Rect {
                height: bar,
                ..inside
            },
            separator: Rect {
                y: inside.y + bar,
                height: separator,
                ..inside
            },
            content: Rect {
                y: inside.y + frame.title_height,
                height: inside.height - frame.title_height,
                ..inside
            },
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct TitlebarButtons {
    pub close: Rect,
    pub hide: Option<Rect>,
    pub maximize: Option<Rect>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitlebarButton {
    Close,
    Hide,
    Maximize,
}

/// How the SSD frame around a window should be painted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameStyle {
    /// Standard 3-layer border using the configured palette.
    Normal,
    /// Parented dialog: mid layer takes the titlebar background colour.
    Dialog,
    /// Non-resizable toplevel: a single 1px outline in the outer border
    /// colour, hugging the content/titlebar with no chunky multi-layer band.
    FixedSize,
}

/// The SSD border thickness to reserve and draw for a given frame style, in
/// logical pixels.
///
/// Non-resizable toplevels ([`FrameStyle::FixedSize`]) collapse the border to
/// a single 1px outline that sits directly against the content/titlebar;
/// every other style uses the configured border width.
pub fn border_width(ui: &UiConfig, frame_style: FrameStyle) -> i32 {
    match (frame_style, ui.style) {
        (FrameStyle::FixedSize, UiStyle::Win3x) => BORDER_OUTER,
        (FrameStyle::FixedSize, UiStyle::Motif) => MOTIF_BORDER_FIXED,
        _ => ui.border_width,
    }
}

struct IconCache {
    size_px: i32,
    close: tiny_skia::Pixmap,
    minimize: tiny_skia::Pixmap,
    maximize: tiny_skia::Pixmap,
    unmaximize: tiny_skia::Pixmap,
}

impl IconCache {
    fn build(size_px: i32) -> Option<Self> {
        let close = rasterize_icon(ICON_CLOSE_SVG, size_px)?;
        let minimize = rasterize_icon(ICON_MINIMIZE_SVG, size_px)?;
        let maximize = rasterize_icon(ICON_MAXIMIZE_SVG, size_px)?;
        let unmaximize = rasterize_icon(ICON_UNMAXIMIZE_SVG, size_px)?;
        Some(Self {
            size_px,
            close,
            minimize,
            maximize,
            unmaximize,
        })
    }
}

/// The titlebar buttons in logical pixels, relative to the titlebar's
/// top-left corner. They fill the bar, above the separator.
pub fn button_rects(
    ui: &UiConfig,
    content_width: i32,
    show_minimize: bool,
    show_maximize: bool,
) -> TitlebarButtons {
    let strip = Rect {
        x: 0,
        y: 0,
        width: content_width,
        height: button_size(ui),
    };
    layout_buttons(strip, button_gap(ui), show_minimize, show_maximize)
}

/// Square buttons as tall as `strip`: close at the left, maximize and hide
/// at the right, `gap` apart.
pub(super) fn layout_buttons(
    strip: Rect,
    gap: i32,
    show_minimize: bool,
    show_maximize: bool,
) -> TitlebarButtons {
    let size = strip.height;
    let y = strip.y;
    let close = Rect {
        x: strip.x,
        y,
        width: size,
        height: size,
    };

    // Right-to-left: maximize is the rightmost (if present), then hide; if
    // maximize is hidden, the hide button slides into the rightmost slot.
    let mut right_x = strip.right() - size;
    let maximize = if show_maximize {
        let r = Rect {
            x: right_x.max(strip.x),
            y,
            width: size,
            height: size,
        };
        right_x -= size + gap;
        Some(r)
    } else {
        None
    };
    let hide = if show_minimize {
        Some(Rect {
            x: right_x.max(strip.x),
            y,
            width: size,
            height: size,
        })
    } else {
        None
    };

    TitlebarButtons {
        close,
        hide,
        maximize,
    }
}

pub fn button_at(
    ui: &UiConfig,
    content_width: i32,
    border_width: i32,
    local_x: i32,
    local_y: i32,
    show_minimize: bool,
    show_maximize: bool,
) -> Option<TitlebarButton> {
    if content_width <= 0 {
        return None;
    }

    let rel_x = local_x - border_width;
    let rel_y = local_y - border_width;
    if rel_x < 0 || rel_y < 0 || rel_x >= content_width || rel_y >= titlebar_height(ui) {
        return None;
    }

    let buttons = button_rects(ui, content_width, show_minimize, show_maximize);
    if buttons.close.contains(rel_x, rel_y) {
        return Some(TitlebarButton::Close);
    }
    if let Some(hide) = buttons.hide {
        if hide.contains(rel_x, rel_y) {
            return Some(TitlebarButton::Hide);
        }
    }
    if let Some(maximize) = buttons.maximize {
        if maximize.contains(rel_x, rel_y) {
            return Some(TitlebarButton::Maximize);
        }
    }

    None
}

/// Titlebar state for a window
pub struct Titlebar {
    /// The wl_surface for the titlebar
    pub surface: Surface,
    /// The river decoration object
    pub decoration: Decoration,
    /// Viewport and fractional-scale handles for the surface
    pub fractional: FractionalSurface,
    /// The pixels the surface is drawn into.
    shm_pool: PixelPool,
    /// Current surface width (logical px)
    pub width: i32,
    /// Current surface height (logical px)
    pub height: i32,
    /// Current buffer width in pixels
    pub buffer_width: i32,
    /// Current buffer height in pixels
    pub buffer_height: i32,
    /// Current content width
    pub content_width: i32,
    /// Current content height
    pub content_height: i32,
    /// Border width (logical px) of the current frame
    pub border_width: i32,
    /// Titlebar height (logical px) of the current frame
    pub titlebar_height: i32,
    /// The scale the buffer is drawn at
    pub scale: Scale,
    /// The frame's parts in buffer pixels
    rects: FrameRects,
    /// Cached icon bitmaps (rasterized from embedded SVGs)
    icon_cache: Option<IconCache>,
    button_cache: Option<ButtonCache>,
    /// Whether titlebar needs redraw
    pub dirty: bool,
    /// Whether the surface currently has a buffer attached (i.e. is visible)
    pub mapped: bool,
    /// Force a full-surface damage on the next commit (set after a (re)alloc
    /// so the compositor picks up the whole new buffer).
    needs_full_damage: bool,
    last_title: Option<String>,
    last_is_active: bool,
    last_is_maximized: bool,
    last_show_minimize: bool,
    last_show_maximize: bool,
    last_frame_style: FrameStyle,
    last_hovered: Option<TitlebarButton>,
    last_left_down: bool,
}

impl Titlebar {
    /// Create a new titlebar
    pub fn new(surface: Surface, decoration: Decoration, fractional: FractionalSurface) -> Self {
        Self {
            surface,
            decoration,
            fractional,
            shm_pool: PixelPool::new("canoe-titlebar"),
            width: 0,
            height: 0,
            buffer_width: 0,
            buffer_height: 0,
            content_width: 0,
            content_height: 0,
            border_width: 0,
            titlebar_height: 0,
            scale: Scale::default(),
            rects: FrameRects::default(),
            icon_cache: None,
            button_cache: None,
            dirty: true,
            mapped: false,
            needs_full_damage: true,
            last_title: None,
            last_is_active: false,
            last_is_maximized: false,
            last_show_minimize: true,
            last_show_maximize: true,
            last_frame_style: FrameStyle::Normal,
            last_hovered: None,
            last_left_down: false,
        }
    }

    /// True once the next commit() will find an attached wl_buffer.
    pub fn is_ready(&self) -> bool {
        self.shm_pool.is_ready()
    }

    /// Record the geometry the next `render()` will draw into. The actual
    /// shm slot is rotated/allocated lazily inside `render()` so a frame that
    /// turns out to be a no-op doesn't burn a new wl_buffer.
    ///
    /// `origin` is where the surface's corner sits on its output: where the
    /// frame's edges fall in the buffer depends on it, so moving the window
    /// redraws the frame whenever that shifts an edge. `fit` says how the
    /// frame takes up the rounding (see [`FrameFit`]).
    #[allow(clippy::too_many_arguments)]
    pub fn ensure_buffer(
        &mut self,
        content_width: i32,
        content_height: i32,
        scale: Scale,
        origin: Origin,
        fit: FrameFit,
        ui: &UiConfig,
        frame_style: FrameStyle,
    ) {
        if content_width <= 0 || content_height <= 0 {
            return;
        }

        let titlebar_height = titlebar_height(ui);
        let border_width = border_width(ui, frame_style);
        // Remember the frame geometry so commit() can damage just the painted
        // border ring + titlebar instead of the whole (mostly transparent) buffer.
        self.border_width = border_width;
        self.titlebar_height = titlebar_height;
        let width = content_width + border_width * 2;
        let height = content_height + titlebar_height + border_width * 2;
        let (buffer_width, buffer_height) =
            self.fractional
                .apply(&self.surface, width, height, &scale, origin);
        if buffer_width <= 0 || buffer_height <= 0 {
            return;
        }
        let rects = FrameRects::new(
            &scale,
            fit,
            origin,
            border_width,
            titlebar_height,
            separator_height(ui),
            content_width,
            content_height,
        );

        if self.width != width
            || self.height != height
            || self.buffer_width != buffer_width
            || self.buffer_height != buffer_height
            || self.scale != scale
            || self.rects != rects
        {
            self.width = width;
            self.height = height;
            self.buffer_width = buffer_width;
            self.buffer_height = buffer_height;
            self.content_width = content_width;
            self.content_height = content_height;
            self.scale = scale;
            self.rects = rects;
            // The icon and button caches are keyed by their pixel size and
            // rebuild themselves when it changes; keeping them saves
            // re-rasterizing the icons every time a move shifts an edge.
            self.dirty = true;
            self.needs_full_damage = true;
        } else {
            self.content_width = content_width;
            self.content_height = content_height;
        }
    }

    fn ensure_icon_cache(&mut self, size_px: i32) -> bool {
        if size_px <= 0 {
            return false;
        }

        let rebuild = match self.icon_cache {
            Some(ref cache) => cache.size_px != size_px,
            None => true,
        };
        if rebuild {
            self.icon_cache = IconCache::build(size_px);
        }

        self.icon_cache.is_some()
    }

    /// Paint the static base frame (borders + titlebar background) with
    /// `renderer`, which must start out fully transparent (the base frame
    /// leaves the content cut-out untouched).
    fn draw_base_frame(renderer: &mut Renderer, params: &BaseFrameParams<'_>) {
        let mut border_colors = if params.is_active {
            params.ui.border_active
        } else {
            params.ui.border_inactive
        };
        let titlebar_bg = if params.is_active {
            params.ui.titlebar_bg_active
        } else {
            params.ui.titlebar_bg_inactive
        };
        match params.frame_style {
            FrameStyle::Normal | FrameStyle::FixedSize => {}
            FrameStyle::Dialog => {
                // The bulk border picks up the titlebar background so the
                // dialog reads as a continuation of the title; outer/inner
                // thin frames stay on the normal palette.
                border_colors.mid = titlebar_bg;
            }
        }
        let rects = params.rects;
        let line = params.scale.line();
        if matches!(params.frame_style, FrameStyle::FixedSize) {
            // Non-resizable toplevels: the border is just the outline,
            // hugging the content.
            fill_ring(renderer, rects.outer, rects.inside, border_colors.outer);
        } else {
            // A thin outer and inner line with the bulk of the border between
            // them, however many device pixels the border comes to.
            let outer_in = rects.outer.inset(line);
            let inner_out = rects.inside.inset(-line);
            fill_ring(renderer, rects.outer, outer_in, border_colors.outer);
            fill_ring(renderer, outer_in, inner_out, border_colors.mid);
            fill_ring(renderer, inner_out, rects.inside, border_colors.inner);
        }

        let bg_argb = rgba_to_argb(titlebar_bg);
        let title = rects.titlebar;
        if title.height > 0 {
            renderer.fill_rect(title.x, title.y, title.width, title.height, bg_argb);

            let buttons = layout_buttons(title, line, params.show_minimize, params.show_maximize);
            let button_border = rgba_to_argb(border_colors.outer);
            let mut divider = |x: i32| {
                if x >= title.x {
                    renderer.fill_rect(x, title.y, line, title.height, button_border);
                }
            };
            divider(buttons.close.right());
            if let Some(hide) = buttons.hide {
                divider(hide.x - line);
            }
            if let Some(maximize) = buttons.maximize {
                divider(maximize.x - line);
            }
        }

        let separator = rects.separator;
        if separator.height > 0 {
            renderer.fill_rect(
                separator.x,
                separator.y,
                separator.width,
                separator.height,
                rgba_to_argb(border_colors.outer),
            );
        }
    }

    fn ensure_button_cache(&mut self, ui: &UiConfig, size_px: i32, bevel: (i32, i32)) {
        if size_px <= 0 {
            return;
        }

        let key = ButtonCacheKey {
            size_px,
            bevel,
            button_bg: ui.button_bg,
            button_highlight: ui.button_highlight,
            button_shadow: ui.button_shadow,
        };
        let needs_rebuild = match self.button_cache {
            Some(ref cache) => cache.key != key,
            None => true,
        };

        if needs_rebuild {
            let button_bg = rgba_to_argb(ui.button_bg);
            let highlight = rgba_to_argb(ui.button_highlight);
            let shadow = rgba_to_argb(ui.button_shadow);
            let close_pressed_bg = rgba_to_argb(BUTTON_BG_PRESSED_LEFT);
            let bevel_button = |pressed| {
                build_button_bevel_cache(size_px, bevel, button_bg, highlight, shadow, pressed)
            };

            self.button_cache = Some(ButtonCache {
                key,
                close_normal: build_button_fill(size_px, button_bg),
                close_pressed: build_button_fill(size_px, close_pressed_bg),
                hide_normal: bevel_button(false),
                hide_pressed: bevel_button(true),
                maximize_normal: bevel_button(false),
                maximize_pressed: bevel_button(true),
            });
        }
    }

    /// Render the titlebar with the given title and state
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        title: Option<&str>,
        is_active: bool,
        is_maximized: bool,
        show_minimize: bool,
        show_maximize: bool,
        frame_style: FrameStyle,
        hovered_button: Option<TitlebarButton>,
        left_down: bool,
        ui: &UiConfig,
    ) -> bool {
        let title_changed = self.last_title.as_deref() != title;
        let state_changed = title_changed
            || self.last_is_active != is_active
            || self.last_is_maximized != is_maximized
            || self.last_show_minimize != show_minimize
            || self.last_show_maximize != show_maximize
            || self.last_frame_style != frame_style
            || self.last_hovered != hovered_button
            || self.last_left_down != left_down;
        if state_changed {
            if title_changed {
                self.last_title = title.map(str::to_owned);
            }
            self.last_is_active = is_active;
            self.last_is_maximized = is_maximized;
            self.last_show_minimize = show_minimize;
            self.last_show_maximize = show_maximize;
            self.last_frame_style = frame_style;
            self.last_hovered = hovered_button;
            self.last_left_down = left_down;
            self.dirty = true;
        }

        if !self.dirty {
            return false;
        }

        let scale = self.scale;
        let rects = self.rects;
        let bevel = (scale.bevel(1), scale.bevel(2));
        let titlebar_height = bar_height(ui);
        let button_size = rects.titlebar.height;
        let icon_size = scale
            .px(icon_size_for_titlebar(titlebar_height))
            .clamp(1, button_size.max(1));
        // The Motif style draws its buttons' glyphs itself.
        let win3x = ui.style == UiStyle::Win3x;
        let icons_ready = win3x && self.ensure_icon_cache(icon_size);
        if win3x {
            self.ensure_button_cache(ui, button_size, bevel);
        }

        let buffer_width = self.buffer_width;
        let buffer_height = self.buffer_height;
        if self.width <= 0
            || self.height <= 0
            || buffer_width <= 0
            || buffer_height <= 0
            || self.content_width <= 0
            || self.content_height <= 0
        {
            return false;
        }

        // The surface spans the whole window, but only the border ring and
        // the titlebar carry pixels: the window's content is left out.
        let hole = frame_hole(&rects);

        #[cfg(feature = "debug-logging")]
        let prep_t0 = std::time::Instant::now();
        let allocated_before = self.shm_pool.allocate_fresh_count();
        if !self.shm_pool.prepare(buffer_width, buffer_height, hole) {
            return false;
        }
        let allocated_fresh = self.shm_pool.allocate_fresh_count() != allocated_before;
        #[cfg(feature = "debug-logging")]
        let prep_us = prep_t0.elapsed().as_micros();

        let paint = FramePaint {
            base: BaseFrameParams {
                ui,
                is_active,
                rects: &rects,
                scale,
                show_minimize,
                show_maximize,
                frame_style,
            },
            title,
            is_maximized,
            hovered_button,
            left_down,
            titlebar_height,
            button_size,
            icon_size,
            bevel,
            icons: self.icon_cache.as_ref().filter(|_| icons_ready),
            buttons: self.button_cache.as_ref(),
        };

        #[cfg(feature = "debug-logging")]
        let draw_t0 = std::time::Instant::now();
        let drawn = self.shm_pool.paint(|renderer| {
            // The buffer still holds the last frame drawn: start from zero.
            renderer.clear();
            paint_frame(renderer, &paint);
        });
        #[cfg(feature = "debug-logging")]
        eprintln!(
            "[canoe titlebar] {}x{} kept={}px alloc_fresh={} prepare={:.2}ms draw={:.2}ms",
            buffer_width,
            buffer_height,
            self.shm_pool.current_buffer().map_or(0, |b| b
                .pieces()
                .iter()
                .map(|p| p.rect.size.w as i64 * p.rect.size.h as i64)
                .sum::<i64>()),
            allocated_fresh,
            prep_us as f64 / 1000.0,
            draw_t0.elapsed().as_micros() as f64 / 1000.0,
        );
        #[cfg(not(feature = "debug-logging"))]
        let _ = allocated_fresh;
        if !drawn {
            return false;
        }
        self.dirty = false;
        true
    }

    /// Commit the titlebar surface
    pub fn commit(&mut self) {
        if let Some(buffer) = self.shm_pool.current_buffer() {
            self.surface.attach(Some(buffer), 0, 0);
            // The decoration surface spans the whole window, but only the
            // border ring and titlebar strip are ever painted -- the content
            // area in the middle stays transparent and never changes. After a
            // (re)alloc we damage everything so the compositor picks up the
            // whole new buffer; afterwards we damage just the frame, which keeps
            // focus changes cheap under fractional scaling where the compositor
            // has to resample every damaged pixel.
            if self.needs_full_damage {
                self.surface
                    .damage_buffer(0, 0, self.buffer_width, self.buffer_height);
                self.needs_full_damage = false;
                #[cfg(feature = "debug-logging")]
                eprintln!(
                    "[canoe damage] FULL  buf={}x{} scale={} damaged={}px (100.0%)",
                    self.buffer_width,
                    self.buffer_height,
                    self.scale.device(),
                    self.buffer_width as i64 * self.buffer_height as i64,
                );
            } else {
                self.damage_frame();
            }
            self.surface.commit();
            // The compositor now owns this buffer until it sends a release
            // event; mark the slot off-limits for the next render.
            self.shm_pool.mark_attached();
            self.mapped = true;
        }
    }

    /// Damage only the painted frame (border ring + titlebar), leaving the
    /// transparent content cut-out in the middle untouched.
    fn damage_frame(&self) {
        // Transparent content cut-out in buffer pixels.
        let content = self.rects.content;
        let cut_x0 = content.x;
        let cut_y0 = content.y;
        let cut_x1 = content.right();
        let cut_y1 = content.bottom();

        // Degenerate geometry (tiny window, missing borders): just damage it all.
        if cut_x1 <= cut_x0 || cut_y1 <= cut_y0 {
            self.surface
                .damage_buffer(0, 0, self.buffer_width, self.buffer_height);
            #[cfg(feature = "debug-logging")]
            eprintln!(
                "[canoe damage] FRAME->FULL (degenerate) buf={}x{} scale={}",
                self.buffer_width,
                self.buffer_height,
                self.scale.device(),
            );
            return;
        }

        let damage = |x: i32, y: i32, w: i32, h: i32| {
            if w > 0 && h > 0 {
                self.surface.damage_buffer(x, y, w, h);
            }
        };
        damage(0, 0, self.buffer_width, cut_y0); // top border + titlebar
        damage(0, cut_y1, self.buffer_width, self.buffer_height - cut_y1); // bottom border
        damage(0, cut_y0, cut_x0, cut_y1 - cut_y0); // left border
        damage(cut_x1, cut_y0, self.buffer_width - cut_x1, cut_y1 - cut_y0); // right border

        #[cfg(feature = "debug-logging")]
        {
            let full_px = self.buffer_width as i64 * self.buffer_height as i64;
            let damaged_px = self.buffer_width as i64 * cut_y0 as i64
                + self.buffer_width as i64 * (self.buffer_height - cut_y1) as i64
                + (cut_x0 as i64 + (self.buffer_width - cut_x1) as i64) * (cut_y1 - cut_y0) as i64;
            eprintln!(
                "[canoe damage] FRAME buf={}x{} scale={} damaged={}px / full={}px ({:.1}%)",
                self.buffer_width,
                self.buffer_height,
                self.scale.device(),
                damaged_px,
                full_px,
                100.0 * damaged_px as f64 / full_px.max(1) as f64,
            );
        }
    }

    /// Detach the buffer so the surface becomes invisible. Used when a window
    /// switches to client-side decoration at runtime.
    pub fn unmap(&mut self) {
        self.surface.attach(None, 0, 0);
        self.surface.commit();
        self.mapped = false;
        self.dirty = true;
        self.needs_full_damage = true;
        self.last_title = None;
        self.last_is_active = false;
        self.last_is_maximized = false;
        self.last_hovered = None;
        self.last_left_down = false;
    }

    /// Limit input to the frame (titlebar + borders), let content receive clicks.
    pub fn update_input_region(&self, ui: &UiConfig, frame_style: FrameStyle) {
        if self.width <= 0 || self.height <= 0 {
            return;
        }

        let mut region = Region::new();
        region.add(0, 0, self.width, self.height);
        if self.content_width > 0 && self.content_height > 0 {
            let titlebar_height = titlebar_height(ui);
            let border_width = border_width(ui, frame_style);
            region.subtract(
                border_width,
                border_width + titlebar_height,
                self.content_width,
                self.content_height,
            );
        }
        self.surface.set_input_region(Some(&region));
    }

    /// Set the offset position relative to window
    pub fn set_offset(&self, x: i32, y: i32) {
        self.decoration.set_offset(x, y);
    }

    /// Sync the next commit with render_finish
    pub fn sync_next_commit(&self) {
        self.decoration.sync_next_commit();
    }
}

/// The area to draw a centered title of `title_width` in: centered on the
/// whole titlebar `strip` when that leaves it clear of the buttons, else
/// pushed aside as far as needed. `area_x` and `area_width` are the area
/// between the buttons, whose inner `padding` on either side the text stays
/// out of. A title that does not fit, or could not be measured, keeps that
/// area and starts at its left.
pub(super) fn center_title(
    strip: Rect,
    area_x: i32,
    area_width: i32,
    padding: i32,
    title_width: Option<i32>,
) -> (i32, i32) {
    let available = area_width - 2 * padding;
    let Some(title_width) = title_width.filter(|w| (1..=available).contains(w)) else {
        return (area_x, area_width);
    };
    let min_x = area_x + padding;
    let max_x = area_x + area_width - padding - title_width;
    let x = (strip.x + (strip.width - title_width) / 2).clamp(min_x, max_x);
    // Keep the area's right edge, so the text is clipped where it was.
    let origin_x = x - padding;
    (origin_x, area_x + area_width - origin_x)
}

fn icon_size_for_titlebar(titlebar_height: i32) -> i32 {
    (titlebar_height * 4 / 5).clamp(6, titlebar_height.max(1))
}

fn rasterize_icon(svg: &str, size_px: i32) -> Option<tiny_skia::Pixmap> {
    let opt = usvg::Options::default();
    let tree = usvg::Tree::from_str(svg, &opt).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(size_px as u32, size_px as u32)?;
    let size = tree.size();
    let scale_x = size_px as f32 / size.width();
    let scale_y = size_px as f32 / size.height();
    let scale = scale_x.min(scale_y);
    let scaled_w = size.width() * scale;
    let scaled_h = size.height() * scale;
    let tx = (size_px as f32 - scaled_w) * 0.5;
    let ty = (size_px as f32 - scaled_h) * 0.5;
    let transform = tiny_skia::Transform::from_scale(scale, scale).post_translate(tx, ty);
    let mut pixmap_mut = pixmap.as_mut();
    resvg::render(&tree, transform, &mut pixmap_mut);
    Some(pixmap)
}

/// Convert RGBA (0xRRGGBBAA) to ARGB (0xAARRGGBB) for wl_shm format
fn rgba_to_argb(rgba: u32) -> u32 {
    let r = (rgba >> 24) & 0xff;
    let g = (rgba >> 16) & 0xff;
    let b = (rgba >> 8) & 0xff;
    let a = rgba & 0xff;
    (a << 24) | (r << 16) | (g << 8) | b
}

fn build_button_fill(size_px: i32, color_argb: u32) -> Vec<u8> {
    if size_px <= 0 {
        return Vec::new();
    }
    let mut pixels = vec![0u8; (size_px * size_px * 4) as usize];
    if let Some(mut renderer) = Renderer::new(&mut pixels, size_px, size_px) {
        renderer.fill_rect(0, 0, size_px, size_px, color_argb);
    }
    pixels
}

fn build_button_bevel_cache(
    size_px: i32,
    bevel: (i32, i32),
    bg_argb: u32,
    highlight_argb: u32,
    shadow_argb: u32,
    pressed: bool,
) -> Vec<u8> {
    if size_px <= 0 {
        return Vec::new();
    }
    let mut pixels = vec![0u8; (size_px * size_px * 4) as usize];
    if let Some(mut renderer) = Renderer::new(&mut pixels, size_px, size_px) {
        draw_button_bevel(
            &mut renderer,
            0,
            0,
            size_px,
            bg_argb,
            highlight_argb,
            shadow_argb,
            pressed,
            bevel,
        );
    }
    pixels
}

/// Fill the ring between `outer` and `inner` (which lies within it).
/// What a frame leaves transparent: the content. `None` if that is nothing.
fn frame_hole(rects: &FrameRects) -> Option<Rectangle<i32, Buffer>> {
    let content = rects.content;
    (content.width > 0 && content.height > 0).then(|| {
        Rectangle::new(
            (content.x, content.y).into(),
            (content.width, content.height).into(),
        )
    })
}

/// Paint a frame with `renderer`, which must start out fully transparent.
fn paint_frame(renderer: &mut Renderer, paint: &FramePaint<'_>) {
    match paint.base.ui.style {
        UiStyle::Win3x => {}
        UiStyle::Motif => return super::motif::paint_frame(renderer, paint),
        UiStyle::Irix => return super::irix::paint_frame(renderer, paint),
    }
    Titlebar::draw_base_frame(renderer, &paint.base);

    let FramePaint {
        ref base,
        title,
        is_maximized,
        hovered_button,
        left_down,
        titlebar_height,
        button_size,
        icon_size,
        bevel,
        icons,
        buttons: button_cache,
    } = *paint;
    let BaseFrameParams {
        ui,
        is_active,
        rects,
        scale,
        show_minimize,
        show_maximize,
        ..
    } = *base;
    let line = scale.line();

    let border_colors = if is_active {
        ui.border_active
    } else {
        ui.border_inactive
    };
    let strip = rects.titlebar;
    if strip.height > 0 {
        let buttons = layout_buttons(strip, line, show_minimize, show_maximize);
        let pressed_hover = if left_down { hovered_button } else { None };
        // Centers the icon in a button, nudged by `offset` when pressed.
        let icon_origin = |button: Rect, offset: i32| {
            (
                button.x + (button.width - icon_size) / 2 + offset,
                button.y + (button.height - icon_size) / 2 + offset,
            )
        };

        let close = buttons.close;
        let close_pressed = pressed_hover == Some(TitlebarButton::Close);
        if let Some(cache) = button_cache {
            let close_bg = if close_pressed {
                &cache.close_pressed
            } else {
                &cache.close_normal
            };
            renderer.blit_argb(close_bg, button_size, button_size, close.x, close.y);
        } else {
            let close_bg = if close_pressed {
                rgba_to_argb(BUTTON_BG_PRESSED_LEFT)
            } else {
                rgba_to_argb(ui.button_bg)
            };
            renderer.fill_rect(close.x, close.y, close.width, close.height, close_bg);
        }
        if let Some(icons) = icons {
            let (x, y) = icon_origin(close, 0);
            renderer.blit_pixmap(&icons.close, x, y);
        } else {
            draw_glyph_close(
                renderer,
                close.x,
                close.y,
                close.width,
                rgba_to_argb(border_colors.outer),
                titlebar_height,
            );
        }

        if let Some(hide) = buttons.hide {
            let hide_pressed = pressed_hover == Some(TitlebarButton::Hide);
            let hide_offset = if hide_pressed { bevel.0 } else { 0 };
            if let Some(cache) = button_cache {
                let hide_bg = if hide_pressed {
                    &cache.hide_pressed
                } else {
                    &cache.hide_normal
                };
                renderer.blit_argb(hide_bg, button_size, button_size, hide.x, hide.y);
            } else {
                draw_button_bevel(
                    renderer,
                    hide.x,
                    hide.y,
                    hide.width,
                    rgba_to_argb(ui.button_bg),
                    rgba_to_argb(ui.button_highlight),
                    rgba_to_argb(ui.button_shadow),
                    hide_pressed,
                    bevel,
                );
            }
            if let Some(icons) = icons {
                let (x, y) = icon_origin(hide, hide_offset);
                renderer.blit_pixmap(&icons.minimize, x, y);
            } else {
                draw_glyph_caret(
                    renderer,
                    hide.x + hide_offset,
                    hide.y + hide_offset,
                    hide.width,
                    rgba_to_argb(border_colors.outer),
                    true,
                    titlebar_height,
                );
            }
        }

        if let Some(maximize) = buttons.maximize {
            let maximize_pressed = pressed_hover == Some(TitlebarButton::Maximize);
            let maximize_offset = if maximize_pressed { bevel.0 } else { 0 };
            if let Some(cache) = button_cache {
                let maximize_bg = if maximize_pressed {
                    &cache.maximize_pressed
                } else {
                    &cache.maximize_normal
                };
                renderer.blit_argb(
                    maximize_bg,
                    button_size,
                    button_size,
                    maximize.x,
                    maximize.y,
                );
            } else {
                draw_button_bevel(
                    renderer,
                    maximize.x,
                    maximize.y,
                    maximize.width,
                    rgba_to_argb(ui.button_bg),
                    rgba_to_argb(ui.button_highlight),
                    rgba_to_argb(ui.button_shadow),
                    maximize_pressed,
                    bevel,
                );
            }
            if let Some(icons) = icons {
                let icon = if is_maximized {
                    &icons.unmaximize
                } else {
                    &icons.maximize
                };
                let (x, y) = icon_origin(maximize, maximize_offset);
                renderer.blit_pixmap(icon, x, y);
            } else if is_maximized {
                draw_glyph_caret_pair(
                    renderer,
                    maximize.x + maximize_offset,
                    maximize.y + maximize_offset,
                    maximize.width,
                    rgba_to_argb(border_colors.outer),
                    titlebar_height,
                );
            } else {
                draw_glyph_caret(
                    renderer,
                    maximize.x + maximize_offset,
                    maximize.y + maximize_offset,
                    maximize.width,
                    rgba_to_argb(border_colors.outer),
                    false,
                    titlebar_height,
                );
            }
        }

        // Render title text if we have a title and font
        if let Some(title_str) = title {
            if !title_str.is_empty() {
                let text_start = close.right() + line;
                let text_padding = scale.px((ui.font_size * 0.5).round().max(0.0) as i32);
                let right_x = buttons
                    .hide
                    .map(|r| r.x)
                    .or_else(|| buttons.maximize.map(|r| r.x))
                    .unwrap_or(strip.right());
                let text_end = (right_x - line - text_padding).min(strip.right());
                let text_width = (text_end - text_start).max(0);
                let (text_start, text_width) = match ui.titlebar_text_align {
                    TitleAlign::Left => (text_start, text_width),
                    TitleAlign::Center => {
                        let font_px = ui.font_size * scale.factor();
                        let measured =
                            font::measure_text(ui.font_name.as_deref(), font_px, title_str);
                        center_title(
                            strip,
                            text_start,
                            text_width,
                            text_padding,
                            measured.map(|w| w as i32),
                        )
                    }
                };
                if text_width > 0 {
                    let text_color = if is_active {
                        ui.titlebar_text_active
                    } else {
                        ui.titlebar_text_inactive
                    };
                    let text_argb = rgba_to_argb(text_color);
                    renderer.render_text(
                        title_str,
                        text_start,
                        strip.y,
                        text_width,
                        strip.height,
                        scale.factor(),
                        text_argb,
                        if is_active {
                            ColorGlyphs::Natural
                        } else {
                            ColorGlyphs::Tinted
                        },
                        ui.font_size,
                        ui.font_name.as_deref(),
                        text_padding,
                    );
                }
            }
        }
    }
}

fn fill_ring(renderer: &mut Renderer, outer: Rect, inner: Rect, color: u32) {
    let argb = rgba_to_argb(color);
    if inner.width <= 0 || inner.height <= 0 {
        renderer.fill_rect(outer.x, outer.y, outer.width, outer.height, argb);
        return;
    }
    renderer.fill_rect(outer.x, outer.y, outer.width, inner.y - outer.y, argb);
    renderer.fill_rect(
        outer.x,
        inner.bottom(),
        outer.width,
        outer.bottom() - inner.bottom(),
        argb,
    );
    renderer.fill_rect(outer.x, inner.y, inner.x - outer.x, inner.height, argb);
    renderer.fill_rect(
        inner.right(),
        inner.y,
        outer.right() - inner.right(),
        inner.height,
        argb,
    );
}

/// A raised button: highlight on the top/left edges, a doubled shadow on the
/// bottom/right. `one` and `two` are how deep the first and second logical
/// pixel of bevel run in device pixels ([`Scale::bevel`]). Pressed, the
/// button sinks: a shadow along the top/left edges only.
#[allow(clippy::too_many_arguments)]
fn draw_button_bevel(
    renderer: &mut Renderer,
    x: i32,
    y: i32,
    size: i32,
    bg_argb: u32,
    highlight_argb: u32,
    shadow_argb: u32,
    pressed: bool,
    (one, two): (i32, i32),
) {
    let (highlight_argb, shadow_argb) = if pressed {
        (shadow_argb, bg_argb)
    } else {
        (highlight_argb, shadow_argb)
    };

    renderer.fill_rect(x, y, size, size, bg_argb);

    // highlight: horizontal, vertical
    renderer.fill_rect(x, y, size, one, highlight_argb);
    renderer.fill_rect(x, y, one, size, highlight_argb);

    if pressed {
        return;
    }

    if size >= one + two {
        // shadow, inner (from `one` in to `two`): horizontal, vertical
        renderer.fill_rect(
            x + one,
            y + size - two,
            size - 2 * one,
            two - one,
            shadow_argb,
        );
        renderer.fill_rect(
            x + size - two,
            y + one,
            two - one,
            size - 2 * one,
            shadow_argb,
        );
    }

    // shadow, outer: horizontal, vertical
    renderer.fill_rect(x, y + size - one, size, one, shadow_argb);
    renderer.fill_rect(x + size - one, y, one, size, shadow_argb);
}

#[allow(clippy::too_many_arguments)]
fn draw_glyph_close(
    renderer: &mut Renderer,
    x: i32,
    y: i32,
    size: i32,
    color_argb: u32,
    titlebar_height: i32,
) {
    let unit = (size / titlebar_height.max(1)).max(1);
    let inner_size = (size - 2 * unit).max(1);
    let line_y = y + unit + (inner_size - unit) / 2;
    let line_x = x + 6 * unit;
    let line_w = size - 12 * unit;
    if line_w > 0 {
        renderer.fill_rect(line_x, line_y, line_w, unit, color_argb);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_glyph_caret(
    renderer: &mut Renderer,
    x: i32,
    y: i32,
    size: i32,
    color_argb: u32,
    down: bool,
    titlebar_height: i32,
) {
    let unit = (size / titlebar_height.max(1)).max(1);
    let span = (titlebar_height / 4).max(2);
    let glyph_height = span * 2 + 1;
    let glyph_height_px = glyph_height * unit;
    let inner_size = (size - 2 * unit).max(1);
    let top_y = y + unit + (inner_size - glyph_height_px) / 2 + 4 * unit;
    let mid_x = x + size / 2;

    for i in 0..=span {
        let row = top_y + i * unit;
        let (start, width) = if down {
            let w = unit + (span - i) * 2 * unit;
            (mid_x - (span - i) * unit, w)
        } else {
            let w = unit + i * 2 * unit;
            (mid_x - i * unit, w)
        };
        renderer.fill_rect(start, row, width, unit, color_argb);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_glyph_caret_pair(
    renderer: &mut Renderer,
    x: i32,
    y: i32,
    size: i32,
    color_argb: u32,
    titlebar_height: i32,
) {
    let unit = (size / titlebar_height.max(1)).max(1);
    let span = (titlebar_height / 4).max(2);
    let glyph_height = span * 2 + 1;
    let glyph_height_px = glyph_height * unit;
    let inner_size = (size - 2 * unit).max(1);
    let gap = unit;
    let total_height = glyph_height_px * 2 + gap;
    let top_y = y + unit + (inner_size - total_height) / 2 + 5 * unit;
    let mid_x = x + size / 2;

    for i in 0..=span {
        let row = top_y + i * unit;
        let width = unit + i * 2 * unit;
        let start = mid_x - i * unit;
        renderer.fill_rect(start, row, width, unit, color_argb);
    }

    let down_top = top_y + glyph_height_px + gap - 5 * unit;
    for i in 0..=span {
        let row = down_top + i * unit;
        let width = unit + (span - i) * 2 * unit;
        let start = mid_x - (span - i) * unit;
        renderer.fill_rect(start, row, width, unit, color_argb);
    }
}

impl Drop for Titlebar {
    fn drop(&mut self) {
        self.shm_pool.destroy();
        self.fractional.destroy();
        // Decoration (role object) must be destroyed before the surface
        self.decoration.destroy();
        self.surface.destroy();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BORDER: i32 = 5;
    const TITLE: i32 = 25;
    const SCALES: [f64; 6] = [1.0, 1.15, 1.25, 1.5, 1.75, 2.0];

    /// The device pixels wlroots draws a box at logical `x`, `w` wide into:
    /// `[round(x·s), round((x + w)·s))`.
    fn device_span(scale: &Scale, x: i32, w: i32) -> (i32, i32) {
        (scale.position(x), scale.position(x + w))
    }

    /// The frame around content `w`×`h` at logical (`x`, `y`) on the output.
    fn frame(scale: &Scale, fit: FrameFit, x: i32, y: i32, w: i32, h: i32) -> DeviceFrame {
        let origin = Origin::new(x - BORDER, y - BORDER - TITLE);
        DeviceFrame::new(scale, fit, origin, BORDER, TITLE, w, h)
    }

    fn content(frame: &DeviceFrame) -> Rect {
        Rect {
            y: frame.inside.y + frame.title_height,
            height: frame.inside.height - frame.title_height,
            ..frame.inside
        }
    }

    /// Either way, the cut-out covers exactly the device pixels the
    /// compositor draws the client's content into.
    fn strip() -> Rect {
        Rect {
            x: 0,
            y: 0,
            width: 400,
            height: 20,
        }
    }

    #[test]
    fn a_short_title_sits_in_the_middle_of_the_titlebar() {
        // Close button on the left up to 20, two buttons on the right from 360.
        let (x, w) = center_title(strip(), 20, 330, 5, Some(100));
        assert_eq!(x + 5, 150);
        assert_eq!(x + w, 350);
    }

    #[test]
    fn a_centered_title_makes_way_for_the_buttons() {
        let (x, w) = center_title(strip(), 20, 330, 5, Some(300));
        assert_eq!(x + 5, 45);
        assert_eq!(x + w, 350);

        let (x, _) = center_title(strip(), 150, 200, 5, Some(100));
        assert_eq!(x + 5, 155);
    }

    #[test]
    fn a_title_too_long_to_center_starts_at_the_left() {
        assert_eq!(center_title(strip(), 20, 330, 5, Some(321)), (20, 330));
        assert_eq!(center_title(strip(), 20, 330, 5, None), (20, 330));
        assert_eq!(center_title(strip(), 20, 8, 5, Some(1)), (20, 8));
    }

    #[test]
    fn cut_out_matches_content_wherever_the_window_sits() {
        for device in SCALES {
            let scale = Scale::new(device);
            for fit in [FrameFit::Tiled, FrameFit::Floating] {
                for x in -12..12 {
                    for y in [-7, 0, 3, 30] {
                        let content = content(&frame(&scale, fit, x, y, 200, 120));
                        let at = format!("{fit:?} at {device}, window at {x},{y}");
                        let (x0, x1) = device_span(&scale, x, 200);
                        let (y0, y1) = device_span(&scale, y, 120);
                        assert_eq!((content.x, content.right()), (x0, x1), "{at}");
                        assert_eq!((content.y, content.bottom()), (y0, y1), "{at}");
                    }
                }
            }
        }
    }

    /// A tiled frame's outer edge is its logical edge, so it meets the screen
    /// edges and its neighbours exactly.
    #[test]
    fn tiled_frames_fill_their_logical_box() {
        for device in SCALES {
            let scale = Scale::new(device);
            for x in -12..12 {
                let frame = frame(&scale, FrameFit::Tiled, x, x + 4, 200, 120);
                let (x0, x1) = device_span(&scale, x - BORDER, 200 + 2 * BORDER);
                let (y0, y1) =
                    device_span(&scale, x + 4 - BORDER - TITLE, 120 + 2 * BORDER + TITLE);
                assert_eq!(
                    frame.outer,
                    Rect::from_edges(x0, y0, x1, y1),
                    "{device} at {x}"
                );
            }
        }
    }

    /// A floating frame's border and titlebar don't change size as the window
    /// moves, and the frame never reaches outside its logical box (so it fits
    /// its surface).
    #[test]
    fn floating_frames_keep_their_size() {
        for device in SCALES {
            let scale = Scale::new(device);
            let reference = frame(&scale, FrameFit::Floating, 0, 0, 200, 120);
            let left = reference.inside.x - reference.outer.x;
            let top = reference.inside.y - reference.outer.y;
            for x in -12..12 {
                for y in -12..12 {
                    let frame = frame(&scale, FrameFit::Floating, x, y, 200, 120);
                    let at = format!("{device}, window at {x},{y}");
                    assert_eq!(frame.title_height, reference.title_height, "{at}");
                    assert_eq!(frame.inside.x - frame.outer.x, left, "{at}");
                    assert_eq!(frame.outer.right() - frame.inside.right(), left, "{at}");
                    assert_eq!(frame.inside.y - frame.outer.y, top, "{at}");
                    assert_eq!(frame.outer.bottom() - frame.inside.bottom(), top, "{at}");

                    let (x0, x1) = device_span(&scale, x - BORDER, 200 + 2 * BORDER);
                    let (y0, y1) =
                        device_span(&scale, y - BORDER - TITLE, 120 + 2 * BORDER + TITLE);
                    assert!(frame.outer.x >= x0 && frame.outer.right() <= x1, "{at}");
                    assert!(frame.outer.y >= y0 && frame.outer.bottom() <= y1, "{at}");
                    // ...and at most a device pixel inside it.
                    assert!(
                        frame.outer.x - x0 <= 1 && x1 - frame.outer.right() <= 1,
                        "{at}"
                    );
                    assert!(
                        frame.outer.y - y0 <= 1 && y1 - frame.outer.bottom() <= 1,
                        "{at}"
                    );
                }
            }
        }
    }

    /// At 1.25, a 5px border is 6 device pixels and a 25px titlebar 31.
    #[test]
    fn floating_sizes_at_one_and_a_quarter() {
        let frame = frame(&Scale::new(1.25), FrameFit::Floating, 2, 0, 100, 80);
        assert_eq!(frame.inside.x - frame.outer.x, 6);
        assert_eq!(frame.title_height, 31);
        // The case that used to leave a gap: content at x = 2 starts at
        // device pixel round(2.5) = 3.
        assert_eq!(frame.inside.x, 3);
    }

    /// Painted piece by piece around its hole, a frame comes out as it does
    /// painted whole, and nothing of it falls into the hole.
    #[test]
    fn frames_paint_the_same_in_pieces() {
        for style in [UiStyle::Win3x, UiStyle::Motif, UiStyle::Irix] {
            frames_of_style_paint_the_same_in_pieces(&UiConfig::for_style(style));
        }
    }

    fn frames_of_style_paint_the_same_in_pieces(ui: &UiConfig) {
        for scale in SCALES.map(Scale::new) {
            let origin = Origin::new(3 - BORDER, 7 - BORDER - TITLE);
            let rects = FrameRects::new(
                &scale,
                FrameFit::Floating,
                origin,
                BORDER,
                TITLE,
                separator_height(ui),
                300,
                160,
            );
            let (w, h) = (rects.outer.right() + 1, rects.outer.bottom() + 1);
            let button_size = rects.titlebar.height;
            let icon_size = scale
                .px(icon_size_for_titlebar(TITLE))
                .clamp(1, button_size.max(1));
            let icons = IconCache::build(icon_size);
            let hole = frame_hole(&rects);
            assert!(hole.is_some());
            for frame_style in [
                FrameStyle::Normal,
                FrameStyle::Dialog,
                FrameStyle::FixedSize,
            ] {
                for is_active in [true, false] {
                    for icons in [None, icons.as_ref()] {
                        let paint = FramePaint {
                            base: BaseFrameParams {
                                ui,
                                is_active,
                                rects: &rects,
                                scale,
                                show_minimize: true,
                                show_maximize: true,
                                frame_style,
                            },
                            title: Some("A window's title"),
                            is_maximized: false,
                            hovered_button: Some(TitlebarButton::Close),
                            left_down: true,
                            titlebar_height: TITLE,
                            button_size,
                            icon_size,
                            bevel: (scale.bevel(1), scale.bevel(2)),
                            icons,
                            buttons: None,
                        };
                        let mut whole = vec![0u8; (w * h * 4) as usize];
                        paint_frame(&mut Renderer::new(&mut whole, w, h).unwrap(), &paint);

                        let buffer = crate::canoe::surface::Buffer::with_hole(w, h, hole).unwrap();
                        buffer.paint(|r| paint_frame(r, &paint));
                        assert!(
                            buffer.to_vec() == whole,
                            "{:?} scale={} style={frame_style:?} active={is_active} icons={}",
                            ui.style,
                            scale.factor(),
                            icons.is_some()
                        );
                    }
                }
            }
        }
    }

    /// In the buffer, the frame sits where its surface puts it.
    #[test]
    fn rects_are_the_frame_seen_from_the_surface() {
        let scale = Scale::new(1.25);
        for fit in [FrameFit::Tiled, FrameFit::Floating] {
            for x in -8..8 {
                let origin = Origin::new(x - BORDER, 2 * x - BORDER - TITLE);
                let device = DeviceFrame::new(&scale, fit, origin, BORDER, TITLE, 100, 80);
                let rects = FrameRects::new(
                    &scale,
                    fit,
                    origin,
                    BORDER,
                    TITLE,
                    SEPARATOR_HEIGHT,
                    100,
                    80,
                );
                let (dx, dy) = (scale.position(origin.x), scale.position(origin.y));
                assert_eq!(rects.outer.translate(dx, dy), device.outer);
                assert_eq!(rects.content.translate(dx, dy), content(&device));
                assert_eq!(rects.titlebar.bottom(), rects.separator.y);
                assert_eq!(rects.separator.bottom(), rects.content.y);
                assert_eq!(
                    rects.titlebar.height + rects.separator.height,
                    device.title_height
                );
                assert!(rects.outer.x >= 0 && rects.outer.y >= 0);
            }
        }
    }

    /// The separator is a line thick and sits between the bar and the
    /// content, leaving every row of the content to the client.
    #[test]
    fn the_separator_sits_above_the_content() {
        for scale in SCALES.map(Scale::new) {
            for fit in [FrameFit::Tiled, FrameFit::Floating] {
                for x in -8..8 {
                    let origin = Origin::new(x - BORDER, x - BORDER - TITLE);
                    let rects = FrameRects::new(
                        &scale,
                        fit,
                        origin,
                        BORDER,
                        TITLE,
                        SEPARATOR_HEIGHT,
                        100,
                        80,
                    );
                    let at = format!("{fit:?} at {}, window at {x}", scale.factor());
                    assert_eq!(rects.separator.height, scale.line(), "{at}");
                    assert_eq!(rects.separator.bottom(), rects.content.y, "{at}");
                    let hole = frame_hole(&rects).unwrap();
                    assert_eq!(hole.loc.y, rects.content.y, "{at}");
                    assert_eq!(hole.size.h, rects.content.height, "{at}");
                }
            }
        }
    }

    /// The buttons fill the bar and leave the separator row alone.
    #[test]
    fn buttons_fill_the_bar_above_the_separator() {
        let ui = UiConfig::default();
        let buttons = button_rects(&ui, 300, true, true);
        let title = titlebar_height(&ui);
        let bar = title - SEPARATOR_HEIGHT;
        for button in [Some(buttons.close), buttons.hide, buttons.maximize] {
            let button = button.unwrap();
            assert_eq!((button.y, button.height, button.width), (0, bar, bar));
        }
        assert_eq!(
            button_at(&ui, 300, BORDER, BORDER + 1, BORDER + bar - 1, true, true),
            Some(TitlebarButton::Close)
        );
        assert_eq!(
            button_at(&ui, 300, BORDER, BORDER + 1, BORDER + bar, true, true),
            None
        );
    }
}

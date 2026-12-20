//! Window menu rendering and interaction.

use crate::binding::Direction;
use crate::config::{UiConfig, UiStyle};
use std::hash::{Hash, Hasher};

use super::geometry::Rect;
use super::motif::{self, Relief, Shades};
use super::render::{ColorGlyphs, Renderer};
use super::scale::{FractionalSurface, Origin, Scale};
use super::surface::{Buffer, LayerSurface, Region, Surface};
use super::{font, OutputId, WindowId};

/// Menu entry data.
#[derive(Debug, Clone)]
pub struct MenuItem {
    pub window_id: WindowId,
    pub title: String,
    pub hidden: bool,
    pub active: bool,
    /// An item of the menu of `window_id`'s icon (xx-iconlet-v1): the
    /// client's id of it, which picking it sends instead of activating the
    /// window.
    pub action: Option<u32>,
    pub mark: MenuMark,
    /// Shown, but can't be picked.
    pub disabled: bool,
    /// A line between items rather than an item.
    pub separator: bool,
}

impl MenuItem {
    /// An item of the window list.
    pub fn window(window_id: WindowId, title: String, hidden: bool, active: bool) -> Self {
        Self {
            window_id,
            title,
            hidden,
            active,
            action: None,
            mark: MenuMark::None,
            disabled: false,
            separator: false,
        }
    }

    /// An entry of the menu the client of `window_id` gave its icon.
    pub fn icon_entry(window_id: WindowId, entry: &IconMenuEntry) -> Self {
        let mut item = Self::window(window_id, String::new(), false, false);
        match entry {
            IconMenuEntry::Item {
                id,
                label,
                mark,
                disabled,
            } => {
                item.title = label.clone();
                item.action = Some(*id);
                item.mark = *mark;
                item.disabled = *disabled;
            }
            IconMenuEntry::Separator => item.separator = true,
        }
        item
    }

    /// Whether the item can be hovered and picked.
    fn selectable(&self) -> bool {
        !self.disabled && !self.separator
    }
}

/// An entry of the menu a client gave its window's desktop icon
/// (xx-iconlet-v1).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum IconMenuEntry {
    Item {
        /// The client's id of the item.
        id: u32,
        label: String,
        mark: MenuMark,
        disabled: bool,
    },
    Separator,
}

/// What is shown left of an item's label besides the window list's marks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum MenuMark {
    #[default]
    None,
    /// A check box, checked or not.
    Check(bool),
    /// A radio button, on or not.
    Radio(bool),
}

/// Window menu surface and state.
///
/// The menu is laid out in logical pixels and drawn at the surface's
/// [`Scale`].
pub struct WindowMenu {
    pub surface: Surface,
    pub layer_surface: LayerSurface,
    pub fractional: FractionalSurface,
    pub buffer: Option<Buffer>,
    /// Surface width (logical px)
    pub width: i32,
    /// Surface height (logical px)
    pub height: i32,
    pub buffer_width: i32,
    pub buffer_height: i32,
    pub scale: Scale,
    pub configured: bool,
    pub items: Vec<MenuItem>,
    pub header_title: Option<String>,
    pub hovered: Option<usize>,
    pub output_id: OutputId,
    pub origin_x: i32,
    pub origin_y: i32,
    pub theme: MenuTheme,
    /// Menu-local position of a pointer that hasn't moved since the menu
    /// opened. Hover stays off until it moves, so releasing the opening
    /// click doesn't pick an item that ended up under the pointer because
    /// the menu was pushed back inside the output.
    hover_hold: Option<(i32, i32)>,
    /// Width of the rows' content, between the borders (logical px)
    inner_width: i32,
    cache: Option<MenuCache>,
}

// Layout metrics, in logical pixels.
const ITEM_PADDING_X: i32 = 11;
const ITEM_PADDING_Y: i32 = 5;
const ICON_SIZE: i32 = 13;
const ICON_GAP: i32 = 8;
const ACTIVE_DIAMOND_SIZE: i32 = 11;
/// Size of a check box.
const CHECK_SIZE: i32 = 11;
/// Height of a separator row.
const SEPARATOR_HEIGHT: i32 = 9;
const FALLBACK_WIDTH: i32 = 160;

/// The flat L-shaped drop shadow below and right of every menu.
const L_SHADOW_SIZE: i32 = 4;
const L_SHADOW_COLOR: u32 = 0x404040FF;

const BORDER_COLOR: u32 = 0x000000FF;

/// The Motif style's menu frame and highlight bevels, in logical pixels.
const MOTIF_BEVEL: i32 = 2;
/// The double line under a Motif menu's title: line, gap, line, gap.
const MOTIF_TITLE_RULE: i32 = 4;
/// The space between an IRIX menu's bevel and its entries, in logical
/// pixels.
const IRIX_MARGIN: i32 = 1;
/// An IRIX menu's separator: a bare etched line between the entries.
const IRIX_SEPARATOR_HEIGHT: i32 = 2;
/// Above and below an IRIX menu entry's text: 4Dwm's 20 pixel entries with
/// its 12 pixel menu font.
const IRIX_ITEM_PADDING_Y: i32 = 4;

#[derive(Debug, Clone)]
pub struct MenuTheme {
    pub style: UiStyle,
    pub font_name: Option<String>,
    pub font_size: f32,
    pub bg: u32,
    pub text: u32,
    pub highlight_bg: u32,
    pub highlight_text: u32,
    pub titlebar_bg: u32,
    pub titlebar_text: u32,
}

#[derive(Clone, Debug, PartialEq)]
struct MenuCacheKey {
    width: i32,
    height: i32,
    scale: Scale,
    font_size: f32,
    bg: u32,
    text: u32,
    highlight_bg: u32,
    highlight_text: u32,
    titlebar_bg: u32,
    titlebar_text: u32,
    items_hash: u64,
    header_hash: u64,
}

#[derive(Clone, Debug)]
struct MenuCache {
    key: MenuCacheKey,
    pixels: Vec<u8>,
}

impl MenuTheme {
    pub fn from_ui(ui: &UiConfig) -> Self {
        // mwm's and 4Dwm's menu titles are part of the menu; Canoe's are
        // styled like an inactive titlebar.
        let (titlebar_bg, titlebar_text) = match ui.style {
            UiStyle::Win3x => (ui.titlebar_bg_inactive, ui.titlebar_text_inactive),
            UiStyle::Motif | UiStyle::Irix => (ui.menu_bg, ui.menu_text),
        };
        Self {
            style: ui.style,
            font_name: ui.font_name.clone(),
            font_size: ui.menu_font_size.unwrap_or(ui.font_size),
            bg: ui.menu_bg,
            text: ui.menu_text,
            highlight_bg: ui.menu_highlight_bg,
            highlight_text: ui.menu_highlight_text,
            titlebar_bg,
            titlebar_text,
        }
    }

    /// Logical pixels of shadow that extend to the right of the menu content.
    pub fn shadow_right(&self) -> i32 {
        self.l_shadow_size()
    }

    /// The flat L-shaped shadow; mwm's and 4Dwm's menus cast none.
    fn l_shadow_size(&self) -> i32 {
        match self.style {
            UiStyle::Win3x => L_SHADOW_SIZE,
            UiStyle::Motif | UiStyle::Irix => 0,
        }
    }

    /// The frame around the rows, in logical pixels: an outline, or a
    /// Motif bevel, with IRIX's margin inside.
    fn frame(&self) -> i32 {
        match self.style {
            UiStyle::Win3x => 1,
            UiStyle::Motif => MOTIF_BEVEL,
            UiStyle::Irix => MOTIF_BEVEL + IRIX_MARGIN,
        }
    }

    /// The height of the title row, in logical pixels.
    fn header_height(&self) -> i32 {
        match self.style {
            UiStyle::Win3x => item_height(self),
            UiStyle::Motif | UiStyle::Irix => item_height(self) + MOTIF_TITLE_RULE,
        }
    }

    /// Logical pixels of shadow that extend below the menu content.
    pub fn shadow_bottom(&self) -> i32 {
        self.l_shadow_size()
    }
}

/// Where the menu's parts land in the buffer, in device pixels.
struct MenuGeometry {
    /// The menu box, border included.
    menu: Rect,
    /// The border's thickness.
    border: i32,
    /// Thin-line thickness.
    line: i32,
}

impl MenuGeometry {
    /// The device-pixel rows `[top, bottom)` of the row starting `top`
    /// logical pixels below the top border.
    fn row(&self, scale: &Scale, top: i32, height: i32) -> (i32, i32) {
        let origin = self.menu.y + self.border;
        (origin + scale.px(top), origin + scale.px(top + height))
    }
}

impl WindowMenu {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        surface: Surface,
        layer_surface: LayerSurface,
        fractional: FractionalSurface,
        output_id: OutputId,
        items: Vec<MenuItem>,
        header_title: Option<String>,
        origin_x: i32,
        origin_y: i32,
        theme: MenuTheme,
        scale: Scale,
    ) -> Self {
        let inner_width = measure_inner_width(&items, &theme, header_title.as_deref(), &scale);
        let rows = rows_height(&items, &theme, header_title.is_some());
        let frame = theme.frame() * 2;
        let width = inner_width + frame + theme.shadow_right();
        let height = rows + frame + theme.shadow_bottom();
        Self {
            surface,
            layer_surface,
            fractional,
            buffer: None,
            width,
            height,
            buffer_width: width,
            buffer_height: height,
            scale,
            configured: false,
            items,
            header_title,
            hovered: None,
            output_id,
            origin_x,
            origin_y,
            theme,
            hover_hold: None,
            inner_width,
            cache: None,
        }
    }

    /// Where item `idx`'s row starts, in logical pixels below the top
    /// border, and its height.
    fn row(&self, idx: usize) -> (i32, i32) {
        let top = self.header_height()
            + self.items[..idx]
                .iter()
                .map(|item| row_height(item, &self.theme))
                .sum::<i32>();
        (top, row_height(&self.items[idx], &self.theme))
    }

    fn geometry(&self) -> MenuGeometry {
        let scale = &self.scale;
        let border = match self.theme.style {
            UiStyle::Win3x => scale.line(),
            UiStyle::Motif => scale.bevel(MOTIF_BEVEL),
            UiStyle::Irix => scale.line() + scale.bevel(MOTIF_BEVEL),
        };
        let rows = rows_height(&self.items, &self.theme, self.header_title.is_some());
        let menu = match self.theme.style {
            UiStyle::Win3x => Rect {
                x: 0,
                y: 0,
                width: scale.px(self.inner_width) + border * 2,
                height: scale.px(rows) + border * 2,
            },
            // A bevel can be deeper than its logical size (two lines at 1.5
            // are four pixels), and nothing lies outside to take that up:
            // the box keeps its logical edges, and the bevel goes inside.
            UiStyle::Motif | UiStyle::Irix => {
                let frame = self.theme.frame() * 2;
                Rect::from_edges(
                    0,
                    0,
                    scale.px(self.inner_width + frame),
                    scale.px(rows + frame),
                )
            }
        };
        MenuGeometry {
            menu,
            border,
            line: scale.line(),
        }
    }

    pub fn item_at(&self, x: i32, y: i32) -> Option<usize> {
        let geometry = self.geometry();
        let (x, y) = (self.scale.px(x), self.scale.px(y));
        let menu = geometry.menu;
        let border = geometry.border;
        if x < menu.x + border
            || x >= menu.x + menu.width - border
            || y < menu.y + border
            || y >= menu.y + menu.height - border
        {
            return None;
        }

        (0..self.items.len())
            .find(|&idx| {
                let (top, height) = self.row(idx);
                let (top, bottom) = geometry.row(&self.scale, top, height);
                y >= top && y < bottom
            })
            .filter(|&idx| self.items[idx].selectable())
    }

    /// Keep items from being hovered by the pointer until it moves away from
    /// the menu-local position (x, y).
    pub fn hold_hover_until_moved(&mut self, x: i32, y: i32) {
        self.hover_hold = Some((x, y));
    }

    pub fn update_hover(&mut self, x: i32, y: i32) -> bool {
        if let Some(hold) = self.hover_hold {
            if !pointer_moved(hold, (x, y)) {
                return false;
            }
            self.hover_hold = None;
        }
        let next = self.item_at(x, y);
        if next != self.hovered {
            self.hovered = next;
            return true;
        }
        false
    }

    pub fn select_next(&mut self) -> bool {
        self.select_step(Direction::Forward)
    }

    /// Move the selection one step in `direction`, wrapping around.
    pub fn select_step(&mut self, direction: Direction) -> bool {
        let next = step_index(self.hovered, self.items.len(), direction);
        if next.is_some() && self.hovered != next {
            self.hovered = next;
            return true;
        }
        false
    }

    pub fn select_window(&mut self, window_id: Option<WindowId>) -> bool {
        let next = window_id.and_then(|id| self.items.iter().position(|item| item.window_id == id));
        if self.hovered != next {
            self.hovered = next;
            return true;
        }
        false
    }

    pub fn ensure_buffer(&mut self, scale: Scale) {
        if self.width <= 0 || self.height <= 0 {
            return;
        }

        let (buffer_width, buffer_height) = self.fractional.apply(
            &self.surface,
            self.width,
            self.height,
            &scale,
            Origin::new(self.origin_x, self.origin_y),
        );
        if buffer_width <= 0 || buffer_height <= 0 {
            return;
        }

        if self.buffer.is_some()
            && self.buffer_width == buffer_width
            && self.buffer_height == buffer_height
            && self.scale == scale
        {
            return;
        }
        self.reset_buffer();

        let Some(buffer) = Buffer::new(buffer_width, buffer_height) else {
            return;
        };
        self.buffer = Some(buffer);
        self.buffer_width = buffer_width;
        self.buffer_height = buffer_height;
        self.scale = scale;
    }

    pub fn reset_buffer(&mut self) {
        self.buffer = None;
    }

    pub fn render(&mut self) {
        if self.buffer.is_none() {
            return;
        }

        if !self.ensure_cache() {
            return;
        }

        let geometry = self.geometry();
        let theme = self.theme.clone();
        let hovered_idx = self.hovered.filter(|&idx| idx < self.items.len());
        let hovered = hovered_idx.map(|idx| (self.items[idx].clone(), self.row(idx)));
        let scale = self.scale;
        let row_ctx = MenuRowContext {
            geometry: &geometry,
            scale: &scale,
            theme: &theme,
        };

        let Some(buffer) = self.buffer.clone() else {
            return;
        };

        buffer.draw(|pixels| {
            let cache_pixels = match self.cache.as_ref() {
                Some(cache) => cache.pixels.as_slice(),
                None => return,
            };
            if cache_pixels.len() != pixels.len() {
                return;
            }
            pixels.copy_from_slice(cache_pixels);

            let mut renderer = match Renderer::new(pixels, self.buffer_width, self.buffer_height) {
                Some(renderer) => renderer,
                None => return,
            };

            if let Some((item, row)) = hovered.as_ref() {
                draw_menu_row(&mut renderer, item, *row, true, &row_ctx);
            }
        });
    }

    pub fn update_input_region(&self) {
        if self.width <= 0 || self.height <= 0 {
            return;
        }

        // The region is in logical pixels: the menu box, measured back from
        // where it's drawn.
        let menu = self.geometry().menu;
        let device = self.scale.device();
        let to_logical = |px: i32| (px as f64 / device).round() as i32;
        let x = to_logical(menu.x);
        let y = to_logical(menu.y);
        let mut region = Region::new();
        region.add(
            x,
            y,
            to_logical(menu.x + menu.width) - x,
            to_logical(menu.y + menu.height) - y,
        );
        self.surface.set_input_region(Some(&region));
    }

    pub fn commit(&self) {
        if let Some(ref buffer) = self.buffer {
            self.surface.attach(Some(buffer), 0, 0);
            self.surface
                .damage_buffer(0, 0, self.buffer_width, self.buffer_height);
            self.surface.commit();
        }
    }

    /// Surface-local offset (x, y) of the point that should sit under the
    /// pointer when the menu is opened: horizontally one half-row-height in
    /// from the menu's left edge, vertically at the vertical center of the
    /// title (first) row.
    pub fn pointer_anchor(&self) -> (i32, i32) {
        let half_row = item_height(&self.theme) / 2;
        (half_row, self.theme.frame() + half_row)
    }

    fn header_height(&self) -> i32 {
        if self.header_title.is_some() {
            self.theme.header_height()
        } else {
            0
        }
    }
}

impl Drop for WindowMenu {
    fn drop(&mut self) {
        self.buffer = None;
        self.fractional.destroy();
        self.layer_surface.destroy();
        self.surface.destroy();
    }
}

/// Height of a row, in logical pixels.
/// Index one step from `current` in `direction` among `len` items, wrapping
/// around. With nothing selected, forward starts at the first item and reverse
/// at the last.
/// Whether the pointer has left `from`, allowing a pixel of slack for the
/// different roundings of global and surface-local pointer positions.
fn pointer_moved(from: (i32, i32), to: (i32, i32)) -> bool {
    (to.0 - from.0).abs() > 1 || (to.1 - from.1).abs() > 1
}

fn step_index(current: Option<usize>, len: usize, direction: Direction) -> Option<usize> {
    if len == 0 {
        return None;
    }
    Some(match (direction, current) {
        (Direction::Forward, Some(idx)) => (idx + 1) % len,
        (Direction::Forward, None) => 0,
        (Direction::Reverse, Some(0) | None) => len - 1,
        (Direction::Reverse, Some(idx)) => idx - 1,
    })
}

fn item_height(theme: &MenuTheme) -> i32 {
    let font_h = theme.font_size.ceil() as i32;
    let padding = match theme.style {
        UiStyle::Win3x | UiStyle::Motif => ITEM_PADDING_Y,
        UiStyle::Irix => IRIX_ITEM_PADDING_Y,
    };
    (font_h + padding * 2).max(1)
}

/// Height of `item`'s row, in logical pixels.
fn row_height(item: &MenuItem, theme: &MenuTheme) -> i32 {
    match (item.separator, theme.style) {
        (false, _) => item_height(theme),
        (true, UiStyle::Win3x | UiStyle::Motif) => SEPARATOR_HEIGHT,
        (true, UiStyle::Irix) => IRIX_SEPARATOR_HEIGHT,
    }
}

/// Height of all rows, the header's included, in logical pixels.
fn rows_height(items: &[MenuItem], theme: &MenuTheme, header: bool) -> i32 {
    let header = if header { theme.header_height() } else { 0 };
    header
        + items
            .iter()
            .map(|item| row_height(item, theme))
            .sum::<i32>()
}

/// Width of the rows between the borders, in logical pixels. The text is
/// measured at the size it will be drawn at, then taken back to logical
/// pixels, so hinting at that size can't push it past its slot.
fn measure_inner_width(
    items: &[MenuItem],
    theme: &MenuTheme,
    header_title: Option<&str>,
    scale: &Scale,
) -> i32 {
    let font_px = scale.px_f(theme.font_size);
    let widest = items
        .iter()
        .map(|item| item.title.as_str())
        .chain(header_title)
        .filter_map(|text| font::measure_text(theme.font_name.as_deref(), font_px, text))
        .reduce(f32::max);
    match widest {
        Some(width) => {
            let text_w = (width / scale.factor()).ceil() as i32;
            ITEM_PADDING_X * 2 + ICON_SIZE + ICON_GAP + text_w
        }
        None => FALLBACK_WIDTH,
    }
}

fn items_hash(items: &[MenuItem]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for item in items {
        item.window_id.hash(&mut hasher);
        item.title.hash(&mut hasher);
        item.hidden.hash(&mut hasher);
        item.active.hash(&mut hasher);
        item.action.hash(&mut hasher);
        item.mark.hash(&mut hasher);
        item.disabled.hash(&mut hasher);
        item.separator.hash(&mut hasher);
    }
    hasher.finish()
}

fn header_hash(header_title: Option<&str>) -> u64 {
    let Some(title) = header_title else {
        return 0;
    };
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    title.hash(&mut hasher);
    hasher.finish()
}

impl WindowMenu {
    fn cache_key(&self) -> MenuCacheKey {
        MenuCacheKey {
            width: self.buffer_width,
            height: self.buffer_height,
            scale: self.scale,
            font_size: self.theme.font_size,
            bg: self.theme.bg,
            text: self.theme.text,
            highlight_bg: self.theme.highlight_bg,
            highlight_text: self.theme.highlight_text,
            titlebar_bg: self.theme.titlebar_bg,
            titlebar_text: self.theme.titlebar_text,
            items_hash: items_hash(&self.items),
            header_hash: header_hash(self.header_title.as_deref()),
        }
    }

    fn ensure_cache(&mut self) -> bool {
        let key = self.cache_key();
        let needs_rebuild = match self.cache {
            Some(ref cache) => cache.key != key,
            None => true,
        };

        if !needs_rebuild {
            return true;
        }

        let mut pixels = vec![0u8; (self.buffer_width * self.buffer_height * 4) as usize];
        let mut renderer = match Renderer::new(&mut pixels, self.buffer_width, self.buffer_height) {
            Some(renderer) => renderer,
            None => return false,
        };

        let geometry = self.geometry();
        let menu = geometry.menu;
        let scale = self.scale;

        draw_menu_shadow(&mut renderer, &self.theme, &geometry, &scale);

        match self.theme.style {
            UiStyle::Win3x => {
                renderer.fill_rect(
                    menu.x,
                    menu.y,
                    menu.width,
                    menu.height,
                    rgba_to_argb(self.theme.bg),
                );
                draw_border_rect(
                    &mut renderer,
                    menu,
                    geometry.line,
                    rgba_to_argb(BORDER_COLOR),
                );
            }
            UiStyle::Motif => {
                let shades = Shades::for_style(self.theme.style, self.theme.bg);
                motif::panel(
                    &mut renderer,
                    menu,
                    geometry.border,
                    Relief::Raised,
                    &shades,
                );
            }
            // The margin inside the bevel keeps a raised entry off it.
            UiStyle::Irix => {
                let shades = Shades::for_style(self.theme.style, self.theme.bg);
                motif::panel(
                    &mut renderer,
                    menu,
                    geometry.border - geometry.line,
                    Relief::Raised,
                    &shades,
                );
            }
        }

        let row_ctx = MenuRowContext {
            geometry: &geometry,
            scale: &scale,
            theme: &self.theme,
        };
        if let Some(title) = self.header_title.as_deref() {
            draw_menu_header(&mut renderer, title, &row_ctx);
        }
        for (idx, item) in self.items.iter().enumerate() {
            draw_menu_row(&mut renderer, item, self.row(idx), false, &row_ctx);
        }

        self.cache = Some(MenuCache { key, pixels });
        true
    }
}

struct MenuRowContext<'a> {
    geometry: &'a MenuGeometry,
    scale: &'a Scale,
    theme: &'a MenuTheme,
}

impl MenuRowContext<'_> {
    /// Fill the row starting `row_top` logical pixels below the top border
    /// and `row_h` high, border to border; returns its device-pixel
    /// `(top, height)`.
    fn fill_row(&self, renderer: &mut Renderer, row: (i32, i32), color_argb: u32) -> (i32, i32) {
        let row = self.row_rect(row);
        renderer.fill_rect(row.x, row.y, row.width, row.height, color_argb);
        (row.y, row.height)
    }

    /// The row starting `row_top` logical pixels below the top border and
    /// `row_h` high, border to border, in device pixels.
    fn row_rect(&self, (row_top, row_h): (i32, i32)) -> Rect {
        let menu = self.geometry.menu;
        let border = self.geometry.border;
        let (top, bottom) = self.geometry.row(self.scale, row_top, row_h);
        // The last row gives up what a deeper bevel takes.
        let bottom = bottom.min(menu.bottom() - border);
        Rect {
            x: menu.x + border,
            y: top,
            width: menu.width - border * 2,
            height: bottom - top,
        }
    }

    /// Device x of a point `x` logical pixels in from the left border.
    fn x(&self, x: i32) -> i32 {
        self.geometry.menu.x + self.geometry.border + self.scale.px(x)
    }

    /// Draw `text` in the row, from `x` to the right border.
    fn text(
        &self,
        renderer: &mut Renderer,
        text: &str,
        x: i32,
        (top, height): (i32, i32),
        color_argb: u32,
        color_glyphs: ColorGlyphs,
    ) {
        let menu = self.geometry.menu;
        let x = self.x(x);
        renderer.render_text(
            text,
            x,
            top,
            menu.x + menu.width - self.geometry.border - x,
            height,
            self.scale.factor(),
            color_argb,
            color_glyphs,
            self.theme.font_size,
            self.theme.font_name.as_deref(),
            0,
        );
    }
}

fn draw_menu_header(renderer: &mut Renderer, title: &str, ctx: &MenuRowContext<'_>) {
    let bg = rgba_to_argb(ctx.theme.titlebar_bg);
    let text_color = rgba_to_argb(ctx.theme.titlebar_text);
    let row = ctx.fill_row(renderer, (0, item_height(ctx.theme)), bg);
    // The header is styled like an inactive titlebar.
    let color_glyphs = ColorGlyphs::Tinted;
    if ctx.theme.style == UiStyle::Win3x {
        ctx.text(
            renderer,
            title,
            ITEM_PADDING_X,
            row,
            text_color,
            color_glyphs,
        );
        return;
    }

    // mwm centers the title over a double line.
    let scale = ctx.scale;
    let rect = ctx.row_rect((0, item_height(ctx.theme)));
    let font_px = scale.px_f(ctx.theme.font_size);
    let text_w = font::measure_text(ctx.theme.font_name.as_deref(), font_px, title)
        .map_or(rect.width, |w| (w.ceil() as i32).min(rect.width));
    renderer.render_text(
        title,
        rect.x + (rect.width - text_w) / 2,
        rect.y,
        text_w,
        rect.height,
        scale.factor(),
        text_color,
        color_glyphs,
        ctx.theme.font_size,
        ctx.theme.font_name.as_deref(),
        0,
    );
    let line = ctx.geometry.line;
    let (rule, _) = ctx
        .geometry
        .row(scale, item_height(ctx.theme), MOTIF_TITLE_RULE);
    renderer.fill_rect(rect.x, rule, rect.width, line, text_color);
    renderer.fill_rect(rect.x, rule + 2 * line, rect.width, line, text_color);
}

fn draw_menu_row(
    renderer: &mut Renderer,
    item: &MenuItem,
    row_rect: (i32, i32),
    is_active: bool,
    ctx: &MenuRowContext<'_>,
) {
    let bg = if is_active {
        rgba_to_argb(ctx.theme.highlight_bg)
    } else {
        rgba_to_argb(ctx.theme.bg)
    };
    let text_color = if is_active {
        rgba_to_argb(ctx.theme.highlight_text)
    } else if item.disabled {
        blend_argb(rgba_to_argb(ctx.theme.text), bg)
    } else {
        rgba_to_argb(ctx.theme.text)
    };
    let icon_color = if is_active {
        text_color
    } else {
        rgba_to_argb(ctx.theme.text)
    };

    let row = match ctx.theme.style {
        UiStyle::Win3x => ctx.fill_row(renderer, row_rect, bg),
        UiStyle::Motif | UiStyle::Irix => {
            // The selected entry is raised, not colored (unless configured).
            let rect = ctx.row_rect(row_rect);
            let relief_bg = if is_active {
                ctx.theme.highlight_bg
            } else {
                ctx.theme.bg
            };
            let shades = Shades::for_style(ctx.theme.style, relief_bg);
            renderer.fill_rect(
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                rgba_to_argb(relief_bg),
            );
            if is_active {
                let depth = ctx.scale.bevel(MOTIF_BEVEL);
                motif::bevel(renderer, rect, depth, Relief::Raised, &shades);
            }
            (rect.y, rect.height)
        }
    };
    let (top, height) = row;
    let scale = ctx.scale;

    if item.separator {
        let menu = ctx.geometry.menu;
        let line = ctx.geometry.line;
        // IRIX's run from margin to margin.
        let inset = match ctx.theme.style {
            UiStyle::Win3x | UiStyle::Motif => ctx.geometry.border + scale.px(ITEM_PADDING_X / 2),
            UiStyle::Irix => ctx.geometry.border,
        };
        let (x, width) = (menu.x + inset, menu.width - inset * 2);
        match ctx.theme.style {
            UiStyle::Win3x => renderer.fill_rect(
                x,
                top + (height - line) / 2,
                width,
                line,
                blend_argb(rgba_to_argb(ctx.theme.text), bg),
            ),
            // Etched in: a shaded line over a lit one.
            UiStyle::Motif | UiStyle::Irix => {
                let shades = Shades::for_style(ctx.theme.style, ctx.theme.bg);
                let at = top + height / 2;
                motif::groove(renderer, true, at, (x, x + width), line, &shades);
            }
        }
        return;
    }

    let icon_x = ctx.x(ITEM_PADDING_X);
    let icon_size = scale.px(ICON_SIZE);
    if item.hidden {
        draw_dashed_rect(
            renderer,
            Rect {
                x: icon_x,
                y: top + (height - icon_size) / 2,
                width: icon_size,
                height: icon_size,
            },
            ctx.geometry.line,
            icon_color,
        );
    }
    if item.active {
        let diamond = scale.px(ACTIVE_DIAMOND_SIZE);
        draw_diamond(
            renderer,
            icon_x + (icon_size - diamond) / 2,
            top + (height - diamond) / 2,
            diamond,
            text_color,
        );
    }
    match item.mark {
        MenuMark::None => {}
        // A filled box marks a checked checkbox; unchecked ones show
        // nothing.
        MenuMark::Check(true) => {
            let size = scale.px(CHECK_SIZE);
            let line = ctx.geometry.line;
            let rect = Rect {
                x: icon_x + (icon_size - size) / 2,
                y: top + (height - size) / 2,
                width: size,
                height: size,
            };
            draw_border_rect(renderer, rect, line, text_color);
            // Filled, a line's gap inside the box.
            let inset = line * 2;
            renderer.fill_rect(
                rect.x + inset,
                rect.y + inset,
                rect.width - inset * 2,
                rect.height - inset * 2,
                text_color,
            );
        }
        MenuMark::Check(false) => {}
        // A diamond marks the radio button that is on; the others show
        // nothing.
        MenuMark::Radio(true) => {
            let size = scale.px(ACTIVE_DIAMOND_SIZE);
            let (x, y) = (icon_x + (icon_size - size) / 2, top + (height - size) / 2);
            draw_diamond(renderer, x, y, size, text_color);
        }
        MenuMark::Radio(false) => {}
    }

    let text_x = ITEM_PADDING_X + ICON_SIZE + ICON_GAP;
    let color_glyphs = if is_active {
        ColorGlyphs::Natural
    } else {
        ColorGlyphs::Tinted
    };
    ctx.text(renderer, &item.title, text_x, row, text_color, color_glyphs);
}

/// Halfway between two opaque ARGB colors.
fn blend_argb(a: u32, b: u32) -> u32 {
    let mix = |shift: u32| ((((a >> shift) & 0xff) + ((b >> shift) & 0xff)) / 2) << shift;
    0xff00_0000 | mix(16) | mix(8) | mix(0)
}

fn rgba_to_argb(rgba: u32) -> u32 {
    let r = (rgba >> 24) & 0xff;
    let g = (rgba >> 16) & 0xff;
    let b = (rgba >> 8) & 0xff;
    let a = rgba & 0xff;
    (a << 24) | (r << 16) | (g << 8) | b
}

fn draw_border_rect(renderer: &mut Renderer, rect: Rect, line: i32, color_argb: u32) {
    if rect.width <= 0 || rect.height <= 0 {
        return;
    }

    let Rect {
        x,
        y,
        width,
        height,
    } = rect;
    renderer.fill_rect(x, y, width, line, color_argb);
    renderer.fill_rect(x, y + height - line, width, line, color_argb);
    renderer.fill_rect(x, y, line, height, color_argb);
    renderer.fill_rect(x + width - line, y, line, height, color_argb);
}

fn draw_menu_shadow(
    renderer: &mut Renderer,
    theme: &MenuTheme,
    geometry: &MenuGeometry,
    scale: &Scale,
) {
    let menu = geometry.menu;
    let l_size = scale.px(theme.l_shadow_size());
    if menu.width <= 0 || menu.height <= 0 || l_size <= 0 {
        return;
    }

    let color = rgba_to_argb(L_SHADOW_COLOR);
    renderer.fill_rect(
        menu.x + l_size,
        menu.y + menu.height,
        menu.width,
        l_size,
        color,
    );
    renderer.fill_rect(
        menu.x + menu.width,
        menu.y + l_size,
        l_size,
        menu.height,
        color,
    );
}

/// A dashed outline `line` device pixels thick, dashes and gaps two lines long.
fn draw_dashed_rect(renderer: &mut Renderer, rect: Rect, line: i32, color_argb: u32) {
    let Rect {
        x,
        y,
        width,
        height,
    } = rect;
    let dash = line * 2;
    let gap = line * 2;
    let mut px = x;
    while px < x + width {
        let segment = (x + width - px).min(dash);
        renderer.fill_rect(px, y, segment, line, color_argb);
        renderer.fill_rect(px, y + height - line, segment, line, color_argb);
        px += dash + gap;
    }

    let mut py = y;
    while py < y + height {
        let segment = (y + height - py).min(dash);
        renderer.fill_rect(x, py, line, segment, color_argb);
        renderer.fill_rect(x + width - line, py, line, segment, color_argb);
        py += dash + gap;
    }
}

fn draw_diamond(renderer: &mut Renderer, x: i32, y: i32, size: i32, color_argb: u32) {
    let half = size / 2;
    for row in 0..size {
        let dist = (half - row).abs();
        let span = size - dist * 2;
        let draw_x = x + dist;
        renderer.fill_rect(draw_x, y + row, span.max(1), 1, color_argb);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::canoe::surface::Layer;

    fn theme() -> MenuTheme {
        MenuTheme {
            style: UiStyle::Win3x,
            font_name: None,
            font_size: 13.0,
            bg: 0xFFFFFFFF,
            text: 0x000000FF,
            highlight_bg: 0x000080FF,
            highlight_text: 0xFFFFFFFF,
            titlebar_bg: 0xC0C0C0FF,
            titlebar_text: 0x000000FF,
        }
    }

    /// A menu of `entries` for window 7's icon, headed by a title.
    pub(crate) fn icon_menu(entries: &[IconMenuEntry]) -> WindowMenu {
        let surface = Surface::new();
        let layer_surface = LayerSurface::new(&surface, Some(1), Layer::Overlay, "test");
        let items = entries
            .iter()
            .map(|entry| MenuItem::icon_entry(7, entry))
            .collect();
        WindowMenu::new(
            surface,
            layer_surface,
            FractionalSurface::new(),
            1,
            items,
            Some("Title".into()),
            0,
            0,
            theme(),
            Scale::default(),
        )
    }

    fn item(id: u32, mark: MenuMark, disabled: bool) -> IconMenuEntry {
        IconMenuEntry::Item {
            id,
            label: format!("Item {id}"),
            mark,
            disabled,
        }
    }

    #[test]
    fn separators_are_short_rows_that_cant_be_picked() {
        let menu = icon_menu(&[
            item(1, MenuMark::None, false),
            IconMenuEntry::Separator,
            item(2, MenuMark::Radio(true), false),
        ]);
        let row_h = item_height(&menu.theme);
        assert_eq!(
            menu.height,
            2 + row_h * 3 + SEPARATOR_HEIGHT + L_SHADOW_SIZE
        );
        // Rows start below the border and the header.
        let y = |row_top: i32| 1 + row_top + 2;
        assert_eq!(menu.item_at(20, y(row_h)), Some(0));
        assert_eq!(menu.item_at(20, y(row_h * 2)), None);
        assert_eq!(menu.item_at(20, y(row_h * 2 + SEPARATOR_HEIGHT)), Some(2));
    }

    /// IRIX 6.5's menus: 20 pixel entries in a 12 pixel font, separated by
    /// a bare etched line.
    #[test]
    fn irix_menus_step_like_irix() {
        let theme = MenuTheme::from_ui(&UiConfig::for_style(UiStyle::Irix));
        let separator = MenuItem::icon_entry(1, &IconMenuEntry::Separator);
        assert_eq!(item_height(&theme), 20);
        assert_eq!(row_height(&separator, &theme), 2);
        assert_eq!(theme.frame(), 3);
    }

    /// Win3x menus cast the flat L-shaped shadow and beveled menus none,
    /// whether window shadows are on or off.
    #[test]
    fn only_win3x_menus_cast_shadows() {
        for style in [UiStyle::Win3x, UiStyle::Motif, UiStyle::Irix] {
            for shadows_enabled in [true, false] {
                let ui = UiConfig {
                    shadows_enabled,
                    ..UiConfig::for_style(style)
                };
                let theme = MenuTheme::from_ui(&ui);
                let shadow = match style {
                    UiStyle::Win3x => L_SHADOW_SIZE,
                    UiStyle::Motif | UiStyle::Irix => 0,
                };
                assert_eq!(theme.shadow_right(), shadow, "{style:?}");
                assert_eq!(theme.shadow_bottom(), shadow, "{style:?}");
            }
        }
    }

    #[test]
    fn disabled_items_cant_be_picked() {
        let menu = icon_menu(&[item(1, MenuMark::Check(false), true)]);
        let row_h = item_height(&menu.theme);
        assert_eq!(menu.item_at(20, 1 + row_h + 2), None);
    }

    #[test]
    fn icon_entries_become_items_that_send_their_id() {
        let entry = item(5, MenuMark::Check(true), false);
        let item = MenuItem::icon_entry(7, &entry);
        assert_eq!((item.window_id, item.action), (7, Some(5)));
        assert_eq!(item.mark, MenuMark::Check(true));
        assert_eq!(item.title, "Item 5");
        assert!(MenuItem::icon_entry(7, &IconMenuEntry::Separator).separator);
    }

    #[test]
    fn pointer_moved_ignores_rounding_slack() {
        assert!(!pointer_moved((10, 20), (10, 20)));
        assert!(!pointer_moved((10, 20), (11, 19)));
        assert!(pointer_moved((10, 20), (12, 20)));
        assert!(pointer_moved((10, 20), (10, 18)));
    }

    #[test]
    fn step_forward_advances_and_wraps() {
        assert_eq!(step_index(Some(0), 3, Direction::Forward), Some(1));
        assert_eq!(step_index(Some(2), 3, Direction::Forward), Some(0));
    }

    #[test]
    fn step_reverse_retreats_and_wraps() {
        assert_eq!(step_index(Some(2), 3, Direction::Reverse), Some(1));
        assert_eq!(step_index(Some(0), 3, Direction::Reverse), Some(2));
    }

    #[test]
    fn step_without_selection_starts_at_the_matching_end() {
        assert_eq!(step_index(None, 3, Direction::Forward), Some(0));
        assert_eq!(step_index(None, 3, Direction::Reverse), Some(2));
    }

    #[test]
    fn step_with_single_item_stays_put() {
        assert_eq!(step_index(Some(0), 1, Direction::Forward), Some(0));
        assert_eq!(step_index(Some(0), 1, Direction::Reverse), Some(0));
    }

    #[test]
    fn step_without_items_selects_nothing() {
        assert_eq!(step_index(None, 0, Direction::Forward), None);
        assert_eq!(step_index(None, 0, Direction::Reverse), None);
    }
}

//! The Motif style: shades derived from a single color, and the bevels mwm
//! builds its frames, menus and icons from.

use super::font;
use super::geometry::Rect;
use super::render::{ColorGlyphs, Renderer};
use super::titlebar::{
    center_title, layout_buttons, FramePaint, FrameRects, FrameStyle, TitlebarButton,
};
use crate::config::{TitleAlign, UiStyle};

/// A background and the two shades a Motif bevel on it is drawn in, as
/// 0xRRGGBBAA.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shades {
    pub bg: u32,
    /// The lit edges: top and left of something raised.
    pub top: u32,
    /// The shaded edges: bottom and right of something raised.
    pub bottom: u32,
}

/// Which way a shade moves from the background.
#[derive(Clone, Copy)]
enum Toward {
    Lighter,
    Darker,
}
use Toward::{Darker, Lighter};

impl Shades {
    /// The shades `style` bevels `bg` in: IRIX's as its display showed
    /// them, the others' as Motif derives them.
    pub fn for_style(style: UiStyle, bg: u32) -> Self {
        match style {
            UiStyle::Irix => super::irix::shades(bg),
            UiStyle::Win3x | UiStyle::Motif => Self::of(bg),
        }
    }

    /// The shades Motif derives from `bg` (`XmeGetDefaultColors`), so a
    /// frame looks like mwm's in whatever color it is given.
    pub fn of(bg: u32) -> Self {
        // Motif works on 16-bit channels.
        const MAX: i64 = 65535;
        const PERCENTILE: i64 = MAX / 100;
        let channel = |shift: u32| ((bg >> shift) & 0xff) as i64 * 257;
        let (r, g, b) = (channel(24), channel(16), channel(8));

        let intensity = (r + g + b) / 3;
        let luminosity = (0.30 * r as f32 + 0.59 * g as f32 + 0.11 * b as f32) as i64;
        let brightness = (intensity * 75 + luminosity * 25) / 100;

        // Each shade is the background taken that many percent of the way
        // to white (lighter) or to black.
        let (top, bottom) = if brightness < 20 * PERCENTILE {
            // Dark: both shades lighter than the background.
            ((Lighter, 50), (Lighter, 30))
        } else if brightness > 93 * PERCENTILE {
            // Light: both darker.
            ((Darker, 70), (Darker, 45))
        } else {
            (
                (Lighter, 50 + brightness * (60 - 50) / MAX),
                (Darker, 60 + brightness * (40 - 60) / MAX),
            )
        };
        let shade = |(towards, percent): (Toward, i64)| {
            let to_8 = |c: i64| {
                let c = match towards {
                    Lighter => c + percent * (MAX - c) / 100,
                    Darker => c - c * percent / 100,
                };
                (c.clamp(0, MAX) >> 8) as u32
            };
            (to_8(r) << 24) | (to_8(g) << 16) | (to_8(b) << 8) | (bg & 0xff)
        };
        Self {
            bg,
            top: shade(top),
            bottom: shade(bottom),
        }
    }
}

/// Which way a bevel faces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Relief {
    Raised,
    Sunken,
}

/// Draw a bevel `depth` device pixels deep just inside `rect`: lit along
/// the top and left edges if `relief` is raised, along the bottom and right
/// if sunken, the two meeting on the diagonal in the corners. The inside is
/// left alone.
pub fn bevel(renderer: &mut Renderer, rect: Rect, depth: i32, relief: Relief, shades: &Shades) {
    let depth = depth.min(rect.width / 2).min(rect.height / 2);
    if depth <= 0 {
        return;
    }
    let (lit, shaded) = match relief {
        Relief::Raised => (shades.top, shades.bottom),
        Relief::Sunken => (shades.bottom, shades.top),
    };
    let (lit, shaded) = (argb(lit), argb(shaded));
    let Rect {
        x,
        y,
        width: w,
        height: h,
    } = rect;
    for i in 0..depth {
        renderer.fill_rect(x, y + i, w - 1 - i, 1, lit);
        renderer.fill_rect(x + i, y, 1, h - 1 - i, lit);
        renderer.fill_rect(x + i, y + h - 1 - i, w - i, 1, shaded);
        renderer.fill_rect(x + w - 1 - i, y + i, 1, h - i, shaded);
    }
}

/// Fill `rect` and raise or sink it in a bevel `depth` deep.
pub fn panel(renderer: &mut Renderer, rect: Rect, depth: i32, relief: Relief, shades: &Shades) {
    renderer.fill_rect(rect.x, rect.y, rect.width, rect.height, argb(shades.bg));
    bevel(renderer, rect, depth, relief, shades);
}

/// A groove cut across a band: a shaded line `line` thick ending at `at`,
/// then a lit one starting there. `horizontal` grooves run along x, from
/// `from` to `to`; vertical ones along y.
pub fn groove(
    renderer: &mut Renderer,
    horizontal: bool,
    at: i32,
    (from, to): (i32, i32),
    line: i32,
    shades: &Shades,
) {
    let len = to - from;
    if len <= 0 {
        return;
    }
    let (shaded, lit) = (argb(shades.bottom), argb(shades.top));
    if horizontal {
        renderer.fill_rect(from, at - line, len, line, shaded);
        renderer.fill_rect(from, at, len, line, lit);
    } else {
        renderer.fill_rect(at - line, from, line, len, shaded);
        renderer.fill_rect(at, from, line, len, lit);
    }
}

/// Paint a window frame as mwm does, with `renderer`, which must start out
/// fully transparent.
///
/// The frame is raised two pixels deep around a band of the frame's color,
/// in which the titlebar and content sit sunken a pixel deep. Resizable
/// windows get grooves across the band where the corner handles end. The
/// titlebar is a row of raised gadgets: the window menu (Canoe's close
/// button) at the left, the title, and minimize and maximize at the right.
pub(super) fn paint_frame(renderer: &mut Renderer, paint: &FramePaint<'_>) {
    let base = &paint.base;
    let ui = base.ui;
    let rects = base.rects;
    let scale = base.scale;
    let shades = Shades::of(if base.is_active {
        ui.titlebar_bg_active
    } else {
        ui.titlebar_bg_inactive
    });
    let thin = scale.bevel(1);
    let fixed = base.frame_style == FrameStyle::FixedSize;
    let outer_depth = if fixed { thin } else { scale.bevel(2) };

    // The band between the outer edge and the inside, raised outside and
    // sunken in.
    let (outer, inside) = (rects.outer, rects.inside);
    fill_band(renderer, outer, inside, argb(shades.bg));
    bevel(renderer, outer, outer_depth, Relief::Raised, &shades);
    bevel(renderer, inside.inset(-thin), thin, Relief::Sunken, &shades);
    if !fixed {
        corner_handles(renderer, rects, (outer_depth, thin), thin, &shades);
    }

    let strip = rects.titlebar;
    if strip.height <= 0 {
        return;
    }
    let buttons = layout_buttons(strip, 0, base.show_minimize, base.show_maximize);
    let pressed = if paint.left_down {
        paint.hovered_button
    } else {
        None
    };
    let relief = |button| {
        if pressed == Some(button) {
            Relief::Sunken
        } else {
            Relief::Raised
        }
    };
    // Glyphs are sized for mwm's 18 pixel buttons and scaled with them.
    let unit = |n: i32, min: i32| ((n * strip.height + 9) / 18).max(min);
    let glyph = |r: &mut Renderer, button: Rect, width: i32, height: i32, relief: Relief| {
        let rect = Rect {
            x: button.x + (button.width - width) / 2,
            y: button.y + (button.height - height) / 2,
            width,
            height,
        };
        bevel(r, rect, thin, relief, &shades);
    };

    let menu = buttons.close;
    panel(renderer, menu, thin, relief(TitlebarButton::Close), &shades);
    glyph(
        renderer,
        menu,
        unit(10, 3),
        unit(4, 2 * thin),
        Relief::Raised,
    );

    if let Some(hide) = buttons.hide {
        panel(renderer, hide, thin, relief(TitlebarButton::Hide), &shades);
        let size = unit(4, 2 * thin);
        glyph(renderer, hide, size, size, Relief::Raised);
    }
    if let Some(maximize) = buttons.maximize {
        panel(
            renderer,
            maximize,
            thin,
            relief(TitlebarButton::Maximize),
            &shades,
        );
        let size = unit(10, 3);
        // A maximized window's glyph is pushed in.
        let glyph_relief = if paint.is_maximized {
            Relief::Sunken
        } else {
            Relief::Raised
        };
        glyph(renderer, maximize, size, size, glyph_relief);
    }

    let title_end = buttons
        .hide
        .or(buttons.maximize)
        .map_or(strip.right(), |r| r.x);
    let title = Rect::from_edges(menu.right(), strip.y, title_end, strip.bottom());
    if title.width <= 0 {
        return;
    }
    panel(renderer, title, thin, Relief::Raised, &shades);

    draw_title(renderer, paint, title.inset(thin));
}

/// Fill the band between `outer` and `inside` with `color` (0xAARRGGBB).
pub(super) fn fill_band(renderer: &mut Renderer, outer: Rect, inside: Rect, color: u32) {
    let mut band = |x0: i32, y0: i32, x1: i32, y1: i32| {
        let rect = Rect::from_edges(x0, y0, x1, y1);
        renderer.fill_rect(rect.x, rect.y, rect.width, rect.height, color);
    };
    band(outer.x, outer.y, outer.right(), inside.y);
    band(outer.x, inside.bottom(), outer.right(), outer.bottom());
    band(outer.x, inside.y, inside.x, inside.bottom());
    band(inside.right(), inside.y, outer.right(), inside.bottom());
}

/// Draw the window's title in `area` of the titlebar, as configured.
pub(super) fn draw_title(renderer: &mut Renderer, paint: &FramePaint<'_>, area: Rect) {
    let base = &paint.base;
    let (ui, scale) = (base.ui, base.scale);
    let Some(text) = paint.title.filter(|t| !t.is_empty()) else {
        return;
    };
    let padding = scale.px((ui.font_size * 0.5).round().max(0.0) as i32);
    let (x, width) = match ui.titlebar_text_align {
        TitleAlign::Left => (area.x, area.width),
        TitleAlign::Center => {
            let measured =
                font::measure_text(ui.font_name.as_deref(), ui.font_size * scale.factor(), text);
            center_title(
                area,
                area.x,
                area.width,
                padding,
                measured.map(|w| w as i32),
            )
        }
    };
    if width <= 0 {
        return;
    }
    let (color, color_glyphs) = if base.is_active {
        (ui.titlebar_text_active, ColorGlyphs::Natural)
    } else {
        (ui.titlebar_text_inactive, ColorGlyphs::Tinted)
    };
    renderer.render_text(
        text,
        x,
        area.y,
        width,
        area.height,
        scale.factor(),
        argb(color),
        color_glyphs,
        ui.font_size,
        ui.font_name.as_deref(),
        padding,
    );
}

/// The grooves where mwm's corner resize handles end: across the band on
/// each side, as far from the corners as the titlebar's buttons reach. They
/// run from `across.0` inside the outer edge to `across.1` outside the
/// inside, cut `line` deep.
pub(super) fn corner_handles(
    renderer: &mut Renderer,
    rects: &FrameRects,
    across: (i32, i32),
    line: i32,
    shades: &Shades,
) {
    let FrameRects {
        outer,
        inside,
        titlebar,
        ..
    } = *rects;
    let (from_outer, from_inside) = across;
    // Measured from the left and the top, the handle reaches past the
    // border and as far as the (square) buttons are wide.
    let corner = (inside.x - outer.x) + titlebar.height;
    let corner_y = (inside.y - outer.y) + titlebar.height;
    let across_x = (outer.x + from_outer, inside.x - from_inside);
    let across_x_right = (inside.right() + from_inside, outer.right() - from_outer);
    let across_y = (outer.y + from_outer, inside.y - from_inside);
    let across_y_bottom = (inside.bottom() + from_inside, outer.bottom() - from_outer);
    if outer.width > 2 * corner + 2 * line {
        for x in [outer.x + corner, outer.right() - corner] {
            groove(renderer, false, x, across_y, line, shades);
            groove(renderer, false, x, across_y_bottom, line, shades);
        }
    }
    if outer.height > 2 * corner_y + 2 * line {
        for y in [outer.y + corner_y, outer.bottom() - corner_y] {
            groove(renderer, true, y, across_x, line, shades);
            groove(renderer, true, y, across_x_right, line, shades);
        }
    }
}

/// 0xRRGGBBAA to the 0xAARRGGBB of `wl_shm` buffers.
pub fn argb(rgba: u32) -> u32 {
    rgba.rotate_right(8)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The colors of mwm's frames in the screenshots the style is modeled on.
    #[test]
    fn shades_match_mwm() {
        let teal = Shades::of(0x5F9EA0FF);
        assert_eq!((teal.top, teal.bottom), (0xB7D4D5FF, 0x2F4F50FF));
        let gray = Shades::of(0xD3D3D3FF);
        assert_eq!((gray.top, gray.bottom), (0xEDEDEDFF, 0x767676FF));
    }

    #[test]
    fn dark_and_light_backgrounds_still_show_their_bevels() {
        let black = Shades::of(0x000000FF);
        assert!(black.top > black.bottom && black.bottom > 0x000000FF);
        let white = Shades::of(0xFFFFFFFF);
        assert!(white.top < white.bottom && white.bottom < 0xFFFFFFFF);
        assert_eq!(Shades::of(0x5F9EA080).top & 0xff, 0x80);
    }

    fn pixel(pixels: &[u8], width: i32, x: i32, y: i32) -> u32 {
        let i = ((y * width + x) * 4) as usize;
        u32::from_ne_bytes(pixels[i..i + 4].try_into().unwrap())
    }

    /// Lit and shaded edges meet on the diagonal, and nothing is drawn twice
    /// or left out of the band.
    #[test]
    fn bevels_meet_on_the_diagonal() {
        let shades = Shades {
            bg: 0x808080FF,
            top: 0xFFFFFFFF,
            bottom: 0x000000FF,
        };
        let (w, h) = (8, 6);
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        let rect = Rect {
            x: 0,
            y: 0,
            width: w,
            height: h,
        };
        bevel(
            &mut Renderer::new(&mut pixels, w, h).unwrap(),
            rect,
            2,
            Relief::Raised,
            &shades,
        );
        let (lit, shaded) = (argb(shades.top), argb(shades.bottom));
        let expected = [
            "LLLLLLLS", //
            "LLLLLLSS", //
            "LL....SS", //
            "LL....SS", //
            "LSSSSSSS", //
            "SSSSSSSS",
        ];
        for (y, row) in expected.iter().enumerate() {
            for (x, c) in row.chars().enumerate() {
                let want = match c {
                    'L' => lit,
                    'S' => shaded,
                    _ => 0,
                };
                assert_eq!(pixel(&pixels, w, x as i32, y as i32), want, "{x},{y}");
            }
        }
    }
}

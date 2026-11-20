//! The IRIX style: 4Dwm's frames, Motif's bevels softened by a second,
//! half-shaded line and outlined in black.

use super::geometry::Rect;
use super::motif::{self, argb, Relief, Shades};
use super::render::Renderer;
use super::titlebar::{layout_buttons, FramePaint, FrameStyle, TitlebarButton};

const BLACK: u32 = 0x000000FF;

/// Halfway between `a` and `b`, both 0xRRGGBBAA.
fn mix(a: u32, b: u32) -> u32 {
    let channel = |shift: u32| ((((a >> shift) & 0xff) + ((b >> shift) & 0xff)) / 2) << shift;
    channel(24) | channel(16) | channel(8) | channel(0)
}

/// Draw a soft bevel `depth` device pixels deep just inside `rect`: the
/// outer half of a raised one in the full shades and the inner half in
/// shades halfway to the background, and the other way around for a sunken
/// one, so either reads as rounded.
pub fn soft_bevel(
    renderer: &mut Renderer,
    rect: Rect,
    depth: i32,
    relief: Relief,
    shades: &Shades,
) {
    let half = Shades {
        bg: shades.bg,
        top: mix(shades.top, shades.bg),
        bottom: mix(shades.bottom, shades.bg),
    };
    let (outside, inside) = match relief {
        Relief::Raised => (shades, &half),
        Relief::Sunken => (&half, shades),
    };
    let outer = (depth + 1) / 2;
    motif::bevel(renderer, rect, outer, relief, outside);
    motif::bevel(renderer, rect.inset(outer), depth - outer, relief, inside);
}

/// Fill `rect` and raise or sink it in a soft bevel `depth` deep.
fn soft_panel(renderer: &mut Renderer, rect: Rect, depth: i32, relief: Relief, shades: &Shades) {
    renderer.fill_rect(rect.x, rect.y, rect.width, rect.height, argb(shades.bg));
    soft_bevel(renderer, rect, depth, relief, shades);
}

/// A `line` thick black outline just inside `rect`.
fn outline(renderer: &mut Renderer, rect: Rect, line: i32) {
    let black = Shades {
        bg: BLACK,
        top: BLACK,
        bottom: BLACK,
    };
    motif::bevel(renderer, rect, line, Relief::Raised, &black);
}

/// A black-outlined `width`×`height` box filled with `bg`, casting a shadow
/// `line` down and to the right, centered in `around`: the titlebar
/// buttons' glyphs.
fn glyph(renderer: &mut Renderer, around: Rect, (width, height): (i32, i32), line: i32, bg: u32) {
    let rect = Rect {
        x: around.x + (around.width - width - line) / 2,
        y: around.y + (around.height - height - line) / 2,
        width,
        height,
    };
    let black = argb(BLACK);
    renderer.fill_rect(rect.x + line, rect.y + line, width, height, black);
    renderer.fill_rect(rect.x, rect.y, width, height, argb(bg));
    outline(renderer, rect, line);
}

/// Paint a window frame as 4Dwm does, with `renderer`, which must start out
/// fully transparent.
///
/// Inside a black outline, the frame is raised around a band of the frame's
/// color, in which the titlebar and content sit sunken, the titlebar boxed
/// in black. Resizable windows get grooves across the band where the corner
/// handles end, as with mwm. The titlebar is a row of raised gadgets: the
/// window menu (Canoe's close button) at the left, the title, and minimize
/// and maximize at the right, each with a black glyph casting a shadow.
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
    let line = scale.line();
    let depth = scale.bevel(2);

    let (outer, inside) = (rects.outer, rects.inside);
    motif::fill_band(renderer, outer, inside, argb(shades.bg));
    outline(renderer, outer, line);
    soft_bevel(renderer, outer.inset(line), depth, Relief::Raised, &shades);
    // Around the inside, a line dark at the top and left and lit at the
    // bottom and right, which the titlebar's box makes black all around.
    let edge = Shades {
        bg: shades.bg,
        top: shades.top,
        bottom: BLACK,
    };
    motif::bevel(renderer, inside.inset(-line), line, Relief::Sunken, &edge);
    soft_bevel(
        renderer,
        inside.inset(-line - depth),
        depth,
        Relief::Sunken,
        &shades,
    );
    if base.frame_style != FrameStyle::FixedSize {
        motif::corner_handles(renderer, rects, (line, line), line, &shades);
    }

    let strip = rects.titlebar;
    if strip.height <= 0 {
        return;
    }
    let black = argb(BLACK);
    let rule = line.min(strip.height);
    renderer.fill_rect(
        inside.right(),
        strip.y - line,
        line,
        strip.height + line,
        black,
    );
    renderer.fill_rect(strip.x, strip.bottom() - rule, strip.width, rule, black);
    let gadgets = Rect {
        height: strip.height - rule,
        ..strip
    };
    if gadgets.height <= 0 {
        return;
    }

    let buttons = layout_buttons(gadgets, 0, base.show_minimize, base.show_maximize);
    let pressed = if paint.left_down {
        paint.hovered_button
    } else {
        None
    };
    let gadget = |r: &mut Renderer, rect: Rect, button: TitlebarButton| {
        let relief = if pressed == Some(button) {
            Relief::Sunken
        } else {
            Relief::Raised
        };
        soft_panel(r, rect, depth, relief, &shades);
    };
    // Glyphs are sized for 4Dwm's 23 pixel buttons and scaled with them.
    let unit = |n: i32, min: i32| ((n * gadgets.height + 11) / 23).max(min);
    let hollow = 2 * line + 1;

    let menu = buttons.close;
    gadget(renderer, menu, TitlebarButton::Close);
    glyph(
        renderer,
        menu,
        (unit(16, hollow), unit(4, hollow)),
        line,
        shades.bg,
    );
    if let Some(hide) = buttons.hide {
        gadget(renderer, hide, TitlebarButton::Hide);
        let size = unit(4, hollow);
        glyph(renderer, hide, (size, size), line, shades.bg);
    }
    if let Some(maximize) = buttons.maximize {
        gadget(renderer, maximize, TitlebarButton::Maximize);
        glyph(
            renderer,
            maximize,
            (unit(14, hollow), unit(16, hollow)),
            line,
            shades.bg,
        );
    }

    let title_end = buttons
        .hide
        .or(buttons.maximize)
        .map_or(gadgets.right(), |r| r.x);
    let title = Rect::from_edges(menu.right(), gadgets.y, title_end, gadgets.bottom());
    if title.width <= 0 {
        return;
    }
    soft_panel(renderer, title, depth, Relief::Raised, &shades);
    motif::draw_title(renderer, paint, title.inset(depth));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(pixels: &[u8], width: i32, x: i32, y: i32) -> u32 {
        let i = ((y * width + x) * 4) as usize;
        u32::from_ne_bytes(pixels[i..i + 4].try_into().unwrap())
    }

    /// A raised soft bevel is lit, then half lit, from the outside in, and
    /// a sunken one the other way around.
    #[test]
    fn soft_bevels_shade_their_inner_half_halfway() {
        let shades = Shades {
            bg: 0x808080FF,
            top: 0xFFFFFFFF,
            bottom: 0x000000FF,
        };
        let half_lit = argb(mix(shades.top, shades.bg));
        let half_shaded = argb(mix(shades.bottom, shades.bg));
        let (lit, shaded) = (argb(shades.top), argb(shades.bottom));
        let (w, h) = (8, 8);
        let rect = Rect {
            x: 0,
            y: 0,
            width: w,
            height: h,
        };
        for (relief, top_left, bottom_right) in [
            (Relief::Raised, [lit, half_lit], [shaded, half_shaded]),
            (Relief::Sunken, [half_shaded, shaded], [half_lit, lit]),
        ] {
            let mut pixels = vec![0u8; (w * h * 4) as usize];
            let mut renderer = Renderer::new(&mut pixels, w, h).unwrap();
            soft_bevel(&mut renderer, rect, 2, relief, &shades);
            for i in 0..2 {
                assert_eq!(pixel(&pixels, w, 3, i), top_left[i as usize]);
                assert_eq!(pixel(&pixels, w, i, 3), top_left[i as usize]);
                assert_eq!(pixel(&pixels, w, 3, h - 1 - i), bottom_right[i as usize]);
                assert_eq!(pixel(&pixels, w, w - 1 - i, 3), bottom_right[i as usize]);
            }
            assert_eq!(pixel(&pixels, w, 3, 3), 0);
        }
    }

    #[test]
    fn mixing_halves_each_channel() {
        assert_eq!(mix(0xFFFFFFFF, 0x000000FF), 0x7F7F7FFF);
        assert_eq!(mix(0xDAD7CAFF, 0xA59F80FF), 0xBFBBA5FF);
    }
}

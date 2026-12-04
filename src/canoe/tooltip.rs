//! Tooltips of desktop icons whose clients gave them one (xx-iconlet-v1),
//! drawn as cartoon speech balloons: a rounded box whose tail points at the
//! icon, casting a hard shadow down and to the right like a Windows 3.1 menu.

use super::font;
use super::menu::MenuTheme;
use super::render::{ColorGlyphs, Renderer};
use super::scale::{FractionalSurface, Origin, Scale};
use super::surface::{Buffer, LayerSurface, Region, Surface};
use super::{OutputId, WindowId};

// Layout metrics, in logical pixels.
const PADDING_X: i32 = 6;
const PADDING_Y: i32 = 3;
/// Space between lines.
const LINE_GAP: i32 = 2;
/// Space between the tip of the tail and the icon.
const ICON_GAP: i32 = 3;
/// At most this many lines are shown.
const MAX_LINES: usize = 20;
/// Radius of the balloon's corners.
const RADIUS: i32 = 5;
/// How far the tail reaches out of the balloon, and how wide it leaves it.
const TAIL_LENGTH: i32 = 9;
const TAIL_WIDTH: i32 = 12;
/// How far the shadow falls to the right and down.
const SHADOW: i32 = 2;

const BORDER_COLOR: u32 = 0x000000FF;
/// The shadow darkens what is behind it to a quarter, as Saudade's does.
const SHADOW_ARGB: u32 = 0xC0000000;

/// Which way the balloon's tail points: at the icon below the balloon, or
/// above it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tail {
    Down,
    Up,
}

/// A tooltip shown next to a desktop icon. It is laid out in logical
/// pixels and drawn at the surface's [`Scale`]; it takes no input.
pub struct IconTooltip {
    pub surface: Surface,
    pub layer_surface: LayerSurface,
    pub fractional: FractionalSurface,
    buffer: Option<Buffer>,
    /// Surface size (logical px)
    pub width: i32,
    pub height: i32,
    buffer_width: i32,
    buffer_height: i32,
    scale: Scale,
    pub configured: bool,
    pub output_id: OutputId,
    /// The window whose icon the tooltip belongs to.
    pub window_id: WindowId,
    /// Where the surface is on its output (logical px).
    pub origin_x: i32,
    pub origin_y: i32,
    /// Which way the tail points, and where its tip is across the surface
    /// (logical px).
    tail: Tail,
    tip_x: i32,
    pub text: String,
    theme: MenuTheme,
}

impl IconTooltip {
    /// A tooltip saying `text` for the icon of `window_id`, which is at
    /// `icon` (x, y, width, height) on an output of `output_size`, all in
    /// logical pixels. It goes above the icon, or below it if there is no
    /// room above, and stays on the output, its tail pointing at the icon.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        surface: Surface,
        layer_surface: LayerSurface,
        fractional: FractionalSurface,
        output_id: OutputId,
        window_id: WindowId,
        text: String,
        icon: (i32, i32, i32, i32),
        output_size: (i32, i32),
        theme: MenuTheme,
        scale: Scale,
    ) -> Self {
        let body = measure(&text, &theme, &scale);
        let Placement {
            x: origin_x,
            y: origin_y,
            tail,
            tip_x,
        } = place(body, icon, output_size);
        let (width, height) = surface_size(body);
        Self {
            surface,
            layer_surface,
            fractional,
            buffer: None,
            width,
            height,
            buffer_width: 0,
            buffer_height: 0,
            scale,
            configured: false,
            output_id,
            window_id,
            origin_x,
            origin_y,
            tail,
            tip_x,
            text,
            theme,
        }
    }

    pub fn reset_buffer(&mut self) {
        self.buffer = None;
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
            && (self.buffer_width, self.buffer_height) == (buffer_width, buffer_height)
            && self.scale == scale
        {
            return;
        }
        self.buffer = Buffer::new(buffer_width, buffer_height);
        self.buffer_width = buffer_width;
        self.buffer_height = buffer_height;
        self.scale = scale;
    }

    pub fn render(&mut self) {
        let Some(buffer) = self.buffer.clone() else {
            return;
        };
        let (w, h) = (self.buffer_width, self.buffer_height);
        let scale = self.scale;
        let theme = &self.theme;
        let line_h = scale.px(line_height(theme));
        let lines = lines(&self.text);
        let balloon = Balloon::new((w, h), &scale, self.tail, self.tip_x);
        let shadow = scale.px(SHADOW) as f32;
        buffer.draw(|pixels| {
            let Some(mut renderer) = Renderer::new(pixels, w, h) else {
                return;
            };
            renderer.clear();
            let line = scale.line();
            balloon
                .moved(shadow, shadow)
                .fill(&mut renderer, 0.0, SHADOW_ARGB);
            balloon.fill(&mut renderer, 0.0, rgba_to_argb(BORDER_COLOR));
            balloon.fill(&mut renderer, line as f32, rgba_to_argb(theme.bg));
            let x = line + scale.px(PADDING_X);
            let right = balloon.right as i32 - line;
            let mut y = balloon.top as i32 + line + scale.px(PADDING_Y);
            for text in lines {
                renderer.render_text(
                    text,
                    x,
                    y,
                    right - x,
                    line_h,
                    scale.factor(),
                    rgba_to_argb(theme.text),
                    ColorGlyphs::Natural,
                    theme.font_size,
                    theme.font_name.as_deref(),
                    0,
                );
                y += line_h + scale.px(LINE_GAP);
            }
        });
    }

    pub fn commit(&self) {
        // The tooltip never takes the pointer from the icon under it.
        self.surface.set_input_region(Some(&Region::new()));
        if let Some(ref buffer) = self.buffer {
            self.surface.attach(Some(buffer), 0, 0);
            self.surface
                .damage_buffer(0, 0, self.buffer_width, self.buffer_height);
            self.surface.commit();
        }
    }
}

impl Drop for IconTooltip {
    fn drop(&mut self) {
        self.buffer = None;
        self.fractional.destroy();
        self.layer_surface.destroy();
        self.surface.destroy();
    }
}

/// The lines of a tooltip's text that are shown.
fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .map(|l| l.trim_end_matches('\r'))
        .take(MAX_LINES)
}

fn line_height(theme: &MenuTheme) -> i32 {
    theme.font_size.ceil() as i32 + 2
}

/// The size of the balloon of a tooltip saying `text`, without its tail and
/// shadow, in logical pixels. The text is measured at the size it will be
/// drawn at. The balloon is wide enough for its tail to leave between its
/// rounded corners.
fn measure(text: &str, theme: &MenuTheme, scale: &Scale) -> (i32, i32) {
    let font_px = scale.px_f(theme.font_size);
    let widest = lines(text)
        .filter_map(|line| font::measure_text(theme.font_name.as_deref(), font_px, line))
        .fold(0.0, f32::max);
    let count = lines(text).count().max(1) as i32;
    let text_w = (widest / scale.factor()).ceil() as i32;
    (
        (text_w + PADDING_X * 2 + 2).max(RADIUS * 2 + TAIL_WIDTH + 2),
        count * line_height(theme) + (count - 1) * LINE_GAP + PADDING_Y * 2 + 2,
    )
}

/// The size of the surface of a tooltip whose balloon is `body`: the tail
/// and shadow too.
fn surface_size((width, height): (i32, i32)) -> (i32, i32) {
    (width + SHADOW, height + TAIL_LENGTH + SHADOW)
}

/// Where a tooltip goes, in logical pixels.
#[derive(Debug, PartialEq, Eq)]
struct Placement {
    /// The surface's corner on the output.
    x: i32,
    y: i32,
    tail: Tail,
    /// The tip of the tail, across the surface.
    tip_x: i32,
}

/// Where a tooltip whose balloon is `body` goes for an icon at `icon` on an
/// output of `output_size`: centered above the icon, or below it without room
/// above, and moved onto the output, its tail pointing at the icon's center.
fn place(
    body: (i32, i32),
    (icon_x, icon_y, icon_w, icon_h): (i32, i32, i32, i32),
    (output_w, output_h): (i32, i32),
) -> Placement {
    let (width, height) = surface_size(body);
    let center = icon_x + icon_w / 2;
    let clamp = |v: i32, size: i32, room: i32| v.min(room - size).max(0);
    let x = clamp(center - body.0 / 2, width, output_w);
    let above = icon_y - ICON_GAP - (body.1 + TAIL_LENGTH);
    let (y, tail) = if above >= 0 {
        (above, Tail::Down)
    } else {
        (icon_y + icon_h + ICON_GAP, Tail::Up)
    };
    Placement {
        x,
        y: clamp(y, height, output_h),
        tail,
        tip_x: (center - x).clamp(0, body.0),
    }
}

/// The outline of a speech balloon, in device pixels: a box with rounded
/// corners and a tail from one of its edges to a tip outside it.
#[derive(Clone, Copy, Debug)]
struct Balloon {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    radius: f32,
    /// Where the tail leaves the box, across it.
    base_left: f32,
    base_right: f32,
    /// The edge the tail leaves from, down the box.
    base_y: f32,
    tip_x: f32,
    tip_y: f32,
}

impl Balloon {
    /// The balloon of a tooltip drawn at `scale` into a buffer of `size`,
    /// leaving room for its shadow, its tail pointing `tail` to `tip_x`
    /// logical pixels across.
    fn new((width, height): (i32, i32), scale: &Scale, tail: Tail, tip_x: i32) -> Self {
        let shadow = scale.px(SHADOW) as f32;
        let length = scale.px(TAIL_LENGTH) as f32;
        let right = width as f32 - shadow;
        let bottom = height as f32 - shadow;
        let (top, bottom, base_y, tip_y) = match tail {
            Tail::Down => (0.0, bottom - length, bottom - length, bottom),
            Tail::Up => (length, bottom, length, 0.0),
        };
        let radius = scale.px_f(RADIUS as f32);
        let half = scale.px_f(TAIL_WIDTH as f32) / 2.0;
        let tip_x = (scale.px(tip_x) as f32).clamp(0.0, right);
        // The tail leaves from the straight part of the edge, as close under
        // its tip as it can.
        let base = tip_x.min(right - radius - half).max(radius + half);
        Self {
            left: 0.0,
            top,
            right,
            bottom,
            radius,
            base_left: base - half,
            base_right: base + half,
            base_y,
            tip_x,
            tip_y,
        }
    }

    /// The balloon moved `dx` right and `dy` down.
    fn moved(self, dx: f32, dy: f32) -> Self {
        Self {
            left: self.left + dx,
            top: self.top + dy,
            right: self.right + dx,
            bottom: self.bottom + dy,
            base_left: self.base_left + dx,
            base_right: self.base_right + dx,
            base_y: self.base_y + dy,
            tip_x: self.tip_x + dx,
            tip_y: self.tip_y + dy,
            ..self
        }
    }

    /// Fill the balloon `inset` pixels inside its outline with `color`, with
    /// hard edges. Filling it inset by the border's width after filling it
    /// whole leaves the border; the tail's inside opens into the box's.
    fn fill(&self, renderer: &mut Renderer, inset: f32, color: u32) {
        for row in 0..renderer.height() {
            for (left, right) in self.spans(row as f32 + 0.5, inset).into_iter().flatten() {
                // The pixels whose centers are in the span.
                let x0 = (left - 0.5).ceil() as i32;
                let x1 = (right - 0.5).ceil() as i32;
                if x1 > x0 {
                    renderer.fill_rect(x0, row, x1 - x0, 1, color);
                }
            }
        }
    }

    /// What of the row at `y` is inside the box and inside the tail, `inset`
    /// pixels in from the outline.
    fn spans(&self, y: f32, inset: f32) -> [Option<(f32, f32)>; 2] {
        [self.box_span(y, inset), self.tail_span(y, inset)]
    }

    fn box_span(&self, y: f32, inset: f32) -> Option<(f32, f32)> {
        let (top, bottom) = (self.top + inset, self.bottom - inset);
        if y < top || y >= bottom {
            return None;
        }
        let radius = (self.radius - inset).max(0.0);
        let into_corner = if y < top + radius {
            top + radius - y
        } else if y > bottom - radius {
            y - (bottom - radius)
        } else {
            0.0
        };
        let dx = radius
            - (radius * radius - into_corner * into_corner)
                .max(0.0)
                .sqrt();
        Some((self.left + inset + dx, self.right - inset - dx))
    }

    fn tail_span(&self, y: f32, inset: f32) -> Option<(f32, f32)> {
        let length = self.tip_y - self.base_y;
        if length == 0.0 {
            return None;
        }
        // How far along the tail the row is, from 0 at its base to 1 at its
        // tip. Inset, it starts inside the box, through the box's border.
        let t = (y - self.base_y) / length;
        if t < -(inset + 1.0) / length.abs() || t > 1.0 {
            return None;
        }
        // A side's slope, across per down, widens a line across it.
        let widen = |base_x: f32| (1.0 + ((self.tip_x - base_x) / length).powi(2)).sqrt();
        let left =
            self.base_left + (self.tip_x - self.base_left) * t + inset * widen(self.base_left);
        let right =
            self.base_right + (self.tip_x - self.base_right) * t - inset * widen(self.base_right);
        (left < right).then_some((left, right))
    }
}

fn rgba_to_argb(rgba: u32) -> u32 {
    let r = (rgba >> 24) & 0xff;
    let g = (rgba >> 16) & 0xff;
    let b = (rgba >> 8) & 0xff;
    let a = rgba & 0xff;
    (a << 24) | (r << 16) | (g << 8) | b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goes_above_the_icon_centered() {
        // A 100x30 balloon is 102x41 with its tail and shadow.
        assert_eq!(
            place((100, 30), (50, 500, 48, 48), (1000, 800)),
            Placement {
                x: 24,
                y: 458,
                tail: Tail::Down,
                tip_x: 50,
            }
        );
    }

    #[test]
    fn goes_below_without_room_above() {
        assert_eq!(
            place((100, 30), (50, 10, 48, 72), (1000, 800)),
            Placement {
                x: 24,
                y: 85,
                tail: Tail::Up,
                tip_x: 50,
            }
        );
    }

    #[test]
    fn stays_on_the_output_pointing_at_the_icon() {
        assert_eq!(
            place((100, 30), (0, 500, 48, 48), (1000, 800)),
            Placement {
                x: 0,
                y: 458,
                tail: Tail::Down,
                tip_x: 24,
            }
        );
        assert_eq!(
            place((100, 30), (952, 500, 48, 48), (1000, 800)),
            Placement {
                x: 898,
                y: 458,
                tail: Tail::Down,
                tip_x: 78,
            }
        );
    }

    #[test]
    fn the_tail_leaves_between_the_corners_toward_its_tip() {
        let scale = Scale::new(1.0);
        // Under the middle of the balloon, the tail goes straight down.
        let balloon = Balloon::new((102, 41), &scale, Tail::Down, 50);
        assert_eq!((balloon.base_left, balloon.base_right), (44.0, 56.0));
        assert_eq!(
            (balloon.base_y, balloon.tip_x, balloon.tip_y),
            (30.0, 50.0, 39.0)
        );
        // At the balloon's end, it leaves past the corner and leans out.
        let balloon = Balloon::new((102, 41), &scale, Tail::Up, 2);
        assert_eq!((balloon.base_left, balloon.base_right), (5.0, 17.0));
        assert_eq!(
            (balloon.top, balloon.base_y, balloon.tip_y),
            (9.0, 9.0, 0.0)
        );
        let (left, right) = balloon.tail_span(0.5, 0.0).unwrap();
        assert!(left < 3.0 && right > 2.0 && right < 4.0);
    }

    #[test]
    fn the_inside_of_the_tail_opens_into_the_box() {
        let balloon = Balloon::new((102, 41), &Scale::new(1.0), Tail::Down, 50);
        // The box's bottom border row is open under the tail, inside it.
        let (left, right) = balloon.tail_span(29.5, 1.0).unwrap();
        assert!(left > 44.0 && left < 46.0 && right > 54.0 && right < 56.0);
        // Its very tip is all border.
        assert_eq!(balloon.tail_span(38.5, 1.0), None);
    }

    #[test]
    fn shows_at_most_max_lines() {
        let text = "a\n".repeat(MAX_LINES + 5);
        assert_eq!(lines(&text).count(), MAX_LINES);
        assert_eq!(lines("one\r\ntwo").collect::<Vec<_>>(), ["one", "two"]);
    }
}

//! One-bit pixel art for Canoe's own cursor sets, made into bitmaps at
//! compile time and scaled up by whole factors only so it stays crisp.

use std::time::Duration;

use super::CursorImage;
use crate::canoe::Rect;

/// One-bit art: `#` black, `.` white, anything else clear.
pub(super) struct Art {
    pub rows: &'static [&'static str],
    pub hotspot: (i32, i32),
    /// Put a white line around the black, so the cursor shows on dark
    /// backgrounds too.
    pub halo: bool,
}

/// The most pixels a [`Bitmap`] has across or down, its halo included.
const MAX: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Pixel {
    Clear,
    Black,
    White,
}

impl Pixel {
    /// The pixel an art character stands for.
    const fn from_art(c: u8) -> Self {
        match c {
            b'#' => Pixel::Black,
            b'.' => Pixel::White,
            _ => Pixel::Clear,
        }
    }
}

/// A cursor at one pixel per art pixel, up to [`MAX`] across and down.
/// Its pixels are a fixed grid, so cursor sets can make it at compile time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Bitmap {
    pub width: i32,
    pub height: i32,
    pub hotspot: (i32, i32),
    /// Row by row, clear past the width and height.
    pixels: [[Pixel; MAX]; MAX],
}

impl Bitmap {
    /// The art as a bitmap. Art more than [`MAX`] pixels across or down
    /// does not compile.
    pub const fn from_art(art: &Art) -> Self {
        let mut bitmap = Self::clear(0, art.rows.len() as i32, art.hotspot);
        let mut y = 0;
        while y < art.rows.len() {
            let row = art.rows[y].as_bytes();
            let mut x = 0;
            while x < row.len() {
                bitmap.pixels[y][x] = Pixel::from_art(row[x]);
                x += 1;
            }
            if row.len() as i32 > bitmap.width {
                bitmap.width = row.len() as i32;
            }
            y += 1;
        }
        if art.halo {
            bitmap.with_halo()
        } else {
            bitmap
        }
    }

    /// A clear bitmap `width` by `height` pixels.
    const fn clear(width: i32, height: i32, hotspot: (i32, i32)) -> Self {
        Self {
            width,
            height,
            hotspot,
            pixels: [[Pixel::Clear; MAX]; MAX],
        }
    }

    /// Where the bitmap is: from (0, 0) to its size.
    const fn bounds(&self) -> Rect {
        Rect {
            x: 0,
            y: 0,
            width: self.width,
            height: self.height,
        }
    }

    /// The pixel at (`x`, `y`), clear outside the bitmap.
    pub const fn at(&self, x: i32, y: i32) -> Pixel {
        if self.bounds().contains(x, y) {
            self.pixels[y as usize][x as usize]
        } else {
            Pixel::Clear
        }
    }

    /// One pixel larger on every side, with white wherever a clear pixel
    /// touches black above, below or beside it. Diagonal steps
    /// keep their stairs, like the black line they follow.
    const fn with_halo(&self) -> Self {
        let halo = self.bounds().inset(-1);
        let hotspot = (self.hotspot.0 - halo.x, self.hotspot.1 - halo.y);
        let mut out = Self::clear(halo.width, halo.height, hotspot);
        let mut y = 0;
        while y < out.height {
            let mut x = 0;
            while x < out.width {
                let (from_x, from_y) = (x + halo.x, y + halo.y);
                let here = self.at(from_x, from_y);
                let clear = matches!(here, Pixel::Clear);
                let white = clear && self.touches_black(from_x, from_y);
                out.set(x, y, if white { Pixel::White } else { here });
                x += 1;
            }
            y += 1;
        }
        out
    }

    /// Makes the pixel at (`x`, `y`) `pixel`.
    const fn set(&mut self, x: i32, y: i32, pixel: Pixel) {
        self.pixels[y as usize][x as usize] = pixel;
    }

    /// Whether a pixel above, below or beside (`x`, `y`) is black.
    const fn touches_black(&self, x: i32, y: i32) -> bool {
        let around = neighbors(x, y);
        let mut i = 0;
        while i < around.len() {
            if matches!(self.at(around[i].0, around[i].1), Pixel::Black) {
                return true;
            }
            i += 1;
        }
        false
    }

    /// This bitmap with `badge` drawn beneath it, the badge's top left corner
    /// at `at`. The hotspot stays this bitmap's.
    pub const fn with_badge(&self, badge: &Bitmap, at: (i32, i32)) -> Self {
        let width = max(self.width, at.0 + badge.width);
        let height = max(self.height, at.1 + badge.height);
        let mut out = Self::clear(width, height, self.hotspot);
        let mut y = 0;
        while y < height {
            let mut x = 0;
            while x < width {
                let mine = self.at(x, y);
                let shown = match mine {
                    Pixel::Clear => badge.at(x - at.0, y - at.1),
                    _ => mine,
                };
                out.set(x, y, shown);
                x += 1;
            }
            y += 1;
        }
        out
    }

    /// Flipped over the diagonal from top left to bottom right.
    pub const fn transposed(&self) -> Self {
        let hotspot = (self.hotspot.1, self.hotspot.0);
        let mut out = Self::clear(self.height, self.width, hotspot);
        let mut y = 0;
        while y < out.height {
            let mut x = 0;
            while x < out.width {
                out.set(x, y, self.at(y, x));
                x += 1;
            }
            y += 1;
        }
        out
    }

    /// Flipped left to right.
    pub const fn mirrored(&self) -> Self {
        let hotspot = (self.width - 1 - self.hotspot.0, self.hotspot.1);
        let mut out = Self::clear(self.width, self.height, hotspot);
        let mut y = 0;
        while y < out.height {
            let mut x = 0;
            while x < out.width {
                out.set(x, y, self.at(self.width - 1 - x, y));
                x += 1;
            }
            y += 1;
        }
        out
    }

    /// As a [`CursorImage`], each pixel drawn as a `factor`×`factor` square.
    pub fn image(&self, factor: i32) -> CursorImage {
        let (width, height) = (self.width * factor, self.height * factor);
        let mut pixels = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                pixels.extend_from_slice(match self.at(x / factor, y / factor) {
                    Pixel::Clear => &[0, 0, 0, 0],
                    Pixel::Black => &[0, 0, 0, 255],
                    Pixel::White => &[255, 255, 255, 255],
                });
            }
        }
        CursorImage {
            pixels,
            size: (width as u16, height as u16),
            hotspot: (
                (self.hotspot.0 * factor) as u16,
                (self.hotspot.1 * factor) as u16,
            ),
            delay: Duration::ZERO,
        }
    }

    /// The bitmap as art again, for readable failures.
    #[cfg(test)]
    pub fn draw(&self) -> String {
        (0..self.height)
            .map(|y| {
                (0..self.width)
                    .map(|x| match self.at(x, y) {
                        Pixel::Clear => ' ',
                        Pixel::Black => '#',
                        Pixel::White => '.',
                    })
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// The pixels left of, right of, above and below (`x`, `y`).
pub(super) const fn neighbors(x: i32, y: i32) -> [(i32, i32); 4] {
    [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)]
}

/// The larger of `a` and `b`, which `Ord::max` can't give at compile time.
const fn max(a: i32, b: i32) -> i32 {
    if a > b {
        a
    } else {
        b
    }
}

/// How many screen pixels each art pixel becomes, for art drawn for a cursor
/// `native` pixels big shown `target` pixels big. At `native` or less it is
/// one, at twice `native` two, and so on.
pub(super) fn factor(native: u32, target: u32) -> i32 {
    ((target + native / 2) / native).max(1) as i32
}

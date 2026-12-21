//! One-bit pixel art for Canoe's own cursor sets, scaled up by whole
//! factors only so it stays crisp.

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Pixel {
    Clear,
    Black,
    White,
}

/// A cursor at one pixel per art pixel.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Bitmap {
    pub width: i32,
    pub height: i32,
    pub hotspot: (i32, i32),
    /// Row by row.
    pub pixels: Vec<Pixel>,
}

impl Bitmap {
    pub fn from_art(art: &Art) -> Self {
        let height = art.rows.len();
        let width = art.rows.iter().map(|row| row.len()).max().unwrap_or(0);
        let mut pixels = vec![Pixel::Clear; width * height];
        for (y, row) in art.rows.iter().enumerate() {
            for (x, c) in row.bytes().enumerate() {
                pixels[y * width + x] = match c {
                    b'#' => Pixel::Black,
                    b'.' => Pixel::White,
                    _ => Pixel::Clear,
                };
            }
        }
        let bitmap = Self {
            width: width as i32,
            height: height as i32,
            hotspot: art.hotspot,
            pixels,
        };
        if art.halo {
            bitmap.with_halo()
        } else {
            bitmap
        }
    }

    /// Where the bitmap is: from (0, 0) to its size.
    fn bounds(&self) -> Rect {
        Rect::from((0, 0, self.width, self.height))
    }

    /// The pixel at (`x`, `y`), clear outside the bitmap.
    pub fn at(&self, x: i32, y: i32) -> Pixel {
        if self.bounds().contains(x, y) {
            self.pixels[(y * self.width + x) as usize]
        } else {
            Pixel::Clear
        }
    }

    /// One pixel larger on every side, with white wherever a clear pixel
    /// touches black above, below or beside it. Diagonal steps
    /// keep their stairs, like the black line they follow.
    fn with_halo(&self) -> Self {
        let halo = self.bounds().inset(-1);
        let mut pixels = Vec::with_capacity((halo.width * halo.height) as usize);
        for y in halo.y..halo.bottom() {
            for x in halo.x..halo.right() {
                let here = self.at(x, y);
                let touches_black = neighbors(x, y)
                    .into_iter()
                    .any(|(nx, ny)| self.at(nx, ny) == Pixel::Black);
                pixels.push(if here == Pixel::Clear && touches_black {
                    Pixel::White
                } else {
                    here
                });
            }
        }
        Self {
            width: halo.width,
            height: halo.height,
            hotspot: (self.hotspot.0 - halo.x, self.hotspot.1 - halo.y),
            pixels,
        }
    }

    /// Flipped over the diagonal from top left to bottom right.
    pub fn transposed(&self) -> Self {
        let mut pixels = Vec::with_capacity(self.pixels.len());
        for x in 0..self.width {
            for y in 0..self.height {
                pixels.push(self.at(x, y));
            }
        }
        Self {
            width: self.height,
            height: self.width,
            hotspot: (self.hotspot.1, self.hotspot.0),
            pixels,
        }
    }

    /// Flipped left to right.
    pub fn mirrored(&self) -> Self {
        let mut pixels = Vec::with_capacity(self.pixels.len());
        for y in 0..self.height {
            for x in (0..self.width).rev() {
                pixels.push(self.at(x, y));
            }
        }
        Self {
            hotspot: (self.width - 1 - self.hotspot.0, self.hotspot.1),
            pixels,
            ..*self
        }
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
        (
            pixels,
            (width as u16, height as u16),
            (
                (self.hotspot.0 * factor) as u16,
                (self.hotspot.1 * factor) as u16,
            ),
        )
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
pub(super) fn neighbors(x: i32, y: i32) -> [(i32, i32); 4] {
    [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)]
}

/// How many screen pixels each art pixel becomes, for art drawn for a cursor
/// `native` pixels big shown `target` pixels big. At `native` or less it is
/// one, at twice `native` two, and so on.
pub(super) fn factor(native: u32, target: u32) -> i32 {
    ((target + native / 2) / native).max(1) as i32
}

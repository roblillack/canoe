//! Canoe's own cursor set, in the style of Windows 3.x: one-bit pixel art,
//! a white arrow outlined in black and black double-headed arrows for
//! resizing. Chosen with `xcursor_theme = "canoe-win3x"`; needs no cursor
//! theme installed. Also drawn when no cursor theme loads at all.
//!
//! The pixels are scaled up by whole factors only, so they stay crisp.

use super::CursorImage;
use crate::canoe::Rect;

/// The theme name that picks this set.
pub const THEME: &str = "canoe-win3x";

/// The size the art is drawn for: at this size or less it is shown at one
/// pixel per pixel, at twice this size at two, and so on.
const NATIVE_SIZE: u32 = 24;

/// One-bit art: `#` black, `.` white, anything else clear.
struct Art {
    rows: &'static [&'static str],
    hotspot: (i32, i32),
    /// Put a white line around the black, so the cursor shows on dark
    /// backgrounds too.
    halo: bool,
}

const ARROW: Art = Art {
    rows: &[
        "#",
        "##",
        "#.#",
        "#..#",
        "#...#",
        "#....#",
        "#.....#",
        "#......#",
        "#.......#",
        "#........#",
        "#.........#",
        "#..........#",
        "#...........#",
        "#......######",
        "#...#..#",
        "#..# #..#",
        "#.#  #..#",
        "##    #..#",
        "#     #..#",
        "       #..#",
        "       #..#",
        "        ##",
    ],
    hotspot: (0, 0),
    halo: false,
};

/// Up and down; turned on its side for left and right.
const SIZE_NS: Art = Art {
    rows: &[
        "    #",
        "   ###",
        "  #####",
        " #######",
        "#########",
        "    #",
        "    #",
        "    #",
        "    #",
        "    #",
        "    #",
        "    #",
        "    #",
        "    #",
        "    #",
        "    #",
        "#########",
        " #######",
        "  #####",
        "   ###",
        "    #",
    ],
    hotspot: (4, 10),
    halo: true,
};

/// Top left to bottom right; mirrored for the other diagonal.
const SIZE_NWSE: Art = Art {
    rows: &[
        "########",
        "#######",
        "######",
        "#####",
        "#####",
        "###  #",
        "##    #",
        "#      #",
        "        #",
        "         #      #",
        "          #    ##",
        "           #  ###",
        "            #####",
        "            #####",
        "           ######",
        "          #######",
        "         ########",
    ],
    hotspot: (8, 8),
    halo: true,
};

const SIZE_ALL: Art = Art {
    rows: &[
        "          #",
        "         ###",
        "        #####",
        "       #######",
        "      #########",
        "          #",
        "    #     #     #",
        "   ##     #     ##",
        "  ###     #     ###",
        " ####     #     ####",
        "#####################",
        " ####     #     ####",
        "  ###     #     ###",
        "   ##     #     ##",
        "    #     #     #",
        "          #",
        "      #########",
        "       #######",
        "        #####",
        "         ###",
        "          #",
    ],
    hotspot: (10, 10),
    halo: true,
};

// Its rows are all short, which rustfmt would pack onto shared lines.
#[rustfmt::skip]
const IBEAM: Art = Art {
    rows: &[
        "### ###",
        "   #",
        "   #",
        "   #",
        "   #",
        "   #",
        "   #",
        "   #",
        "   #",
        "   #",
        "   #",
        "   #",
        "   #",
        "   #",
        "   #",
        "   #",
        "   #",
        "   #",
        "   #",
        "   #",
        "### ###",
    ],
    hotspot: (3, 10),
    halo: true,
};

const CROSS: Art = Art {
    rows: &[
        "          #",
        "          #",
        "          #",
        "          #",
        "          #",
        "          #",
        "          #",
        "          #",
        "          #",
        "          #",
        "#####################",
        "          #",
        "          #",
        "          #",
        "          #",
        "          #",
        "          #",
        "          #",
        "          #",
        "          #",
        "          #",
    ],
    hotspot: (10, 10),
    halo: true,
};

const HOURGLASS: Art = Art {
    rows: &[
        "###############",
        "###############",
        " #...........#",
        " #...........#",
        " #.#########.#",
        "  #.#######.#",
        "   #.#####.#",
        "    #.###.#",
        "     #.#.#",
        "      #.#",
        "      #.#",
        "     #...#",
        "    #..#..#",
        "   #...#...#",
        "  #...###...#",
        " #...#####...#",
        " #..#######..#",
        " #.#########.#",
        "###############",
        "###############",
    ],
    hotspot: (7, 10),
    halo: true,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    Arrow,
    SizeNs,
    SizeWe,
    SizeNwse,
    SizeNesw,
    SizeAll,
    IBeam,
    Cross,
    Wait,
}

/// The shape drawn for cursor `name`, a CSS name or one of the older X11
/// names. Windows 3.x had no hand, no help and no forbidden cursor, so those
/// and anything else unknown get the arrow.
fn shape(name: &str) -> Shape {
    match name {
        "n-resize" | "s-resize" | "ns-resize" | "row-resize" | "top_side" | "bottom_side"
        | "sb_v_double_arrow" => Shape::SizeNs,
        "e-resize" | "w-resize" | "ew-resize" | "col-resize" | "left_side" | "right_side"
        | "sb_h_double_arrow" => Shape::SizeWe,
        "nw-resize" | "se-resize" | "nwse-resize" | "top_left_corner" | "bottom_right_corner" => {
            Shape::SizeNwse
        }
        "ne-resize" | "sw-resize" | "nesw-resize" | "top_right_corner" | "bottom_left_corner" => {
            Shape::SizeNesw
        }
        "all-scroll" | "all-resize" | "move" | "grabbing" | "dnd-move" | "fleur" => Shape::SizeAll,
        "text" | "vertical-text" | "xterm" => Shape::IBeam,
        "crosshair" | "cell" | "cross" | "tcross" => Shape::Cross,
        "wait" | "progress" | "watch" => Shape::Wait,
        _ => Shape::Arrow,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pixel {
    Clear,
    Black,
    White,
}

/// A cursor at one pixel per art pixel.
#[derive(Clone, Debug, PartialEq)]
struct Bitmap {
    width: i32,
    height: i32,
    hotspot: (i32, i32),
    /// Row by row.
    pixels: Vec<Pixel>,
}

impl Bitmap {
    fn from_art(art: &Art) -> Self {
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
    fn at(&self, x: i32, y: i32) -> Pixel {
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
    fn transposed(&self) -> Self {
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
    fn mirrored(&self) -> Self {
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
}

/// The pixels left of, right of, above and below (`x`, `y`).
fn neighbors(x: i32, y: i32) -> [(i32, i32); 4] {
    [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)]
}

fn bitmap(shape: Shape) -> Bitmap {
    match shape {
        Shape::Arrow => Bitmap::from_art(&ARROW),
        Shape::SizeNs => Bitmap::from_art(&SIZE_NS),
        Shape::SizeWe => Bitmap::from_art(&SIZE_NS).transposed(),
        Shape::SizeNwse => Bitmap::from_art(&SIZE_NWSE),
        Shape::SizeNesw => Bitmap::from_art(&SIZE_NWSE).mirrored(),
        Shape::SizeAll => Bitmap::from_art(&SIZE_ALL),
        Shape::IBeam => Bitmap::from_art(&IBEAM),
        Shape::Cross => Bitmap::from_art(&CROSS),
        Shape::Wait => Bitmap::from_art(&HOURGLASS),
    }
}

/// How many screen pixels each art pixel becomes for a cursor `target`
/// pixels big.
fn factor(target: u32) -> i32 {
    ((target + NATIVE_SIZE / 2) / NATIVE_SIZE).max(1) as i32
}

/// Cursor `name` for a cursor `target` pixels big.
pub fn image(name: &str, target: u32) -> CursorImage {
    let bitmap = bitmap(shape(name));
    let factor = factor(target);
    let (width, height) = (bitmap.width * factor, bitmap.height * factor);
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            rgba.extend_from_slice(match bitmap.at(x / factor, y / factor) {
                Pixel::Clear => &[0, 0, 0, 0],
                Pixel::Black => &[0, 0, 0, 255],
                Pixel::White => &[255, 255, 255, 255],
            });
        }
    }
    (
        rgba,
        (width as u16, height as u16),
        (
            (bitmap.hotspot.0 * factor) as u16,
            (bitmap.hotspot.1 * factor) as u16,
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: &[Shape] = &[
        Shape::Arrow,
        Shape::SizeNs,
        Shape::SizeWe,
        Shape::SizeNwse,
        Shape::SizeNesw,
        Shape::SizeAll,
        Shape::IBeam,
        Shape::Cross,
        Shape::Wait,
    ];

    /// The bitmap as art again, for readable failures.
    fn draw(bitmap: &Bitmap) -> String {
        (0..bitmap.height)
            .map(|y| {
                (0..bitmap.width)
                    .map(|x| match bitmap.at(x, y) {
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

    #[test]
    fn test_hotspots_are_on_the_cursor() {
        for &shape in ALL {
            let bitmap = bitmap(shape);
            let (x, y) = bitmap.hotspot;
            assert_ne!(
                bitmap.at(x, y),
                Pixel::Clear,
                "{shape:?} hotspot {x},{y}:\n{}",
                draw(&bitmap)
            );
        }
    }

    #[test]
    fn test_halo_surrounds_black() {
        // The arrow is outlined in black itself.
        for &shape in &ALL[1..] {
            let bitmap = bitmap(shape);
            for y in 0..bitmap.height {
                for x in 0..bitmap.width {
                    if bitmap.at(x, y) != Pixel::Black {
                        continue;
                    }
                    for (nx, ny) in neighbors(x, y) {
                        assert_ne!(
                            bitmap.at(nx, ny),
                            Pixel::Clear,
                            "{shape:?} at {x},{y}:\n{}",
                            draw(&bitmap)
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn test_resize_arrows_are_symmetric() {
        let ns = bitmap(Shape::SizeNs);
        assert_eq!(draw(&ns.transposed()), draw(&bitmap(Shape::SizeWe)));
        for shape in [
            Shape::SizeNs,
            Shape::SizeWe,
            Shape::SizeNwse,
            Shape::SizeNesw,
        ] {
            let bitmap = bitmap(shape);
            // Turned by half a circle, a double-headed arrow is itself.
            let turned: Vec<Pixel> = bitmap.pixels.iter().rev().copied().collect();
            assert_eq!(turned, bitmap.pixels, "{shape:?}:\n{}", draw(&bitmap));
        }
    }

    #[test]
    fn test_names() {
        assert_eq!(shape("default"), Shape::Arrow);
        assert_eq!(shape("pointer"), Shape::Arrow);
        assert_eq!(shape("se-resize"), Shape::SizeNwse);
        assert_eq!(shape("top_right_corner"), Shape::SizeNesw);
        assert_eq!(shape("sb_h_double_arrow"), Shape::SizeWe);
        assert_eq!(shape("text"), Shape::IBeam);
    }

    #[test]
    fn test_scales_by_whole_pixels() {
        let (pixels, size, hotspot) = image("default", 24);
        assert_eq!(size, (13, 22));
        assert_eq!(hotspot, (0, 0));
        assert_eq!(pixels.len(), 13 * 22 * 4);

        let (pixels, size, hotspot) = image("default", 48);
        assert_eq!(size, (26, 44));
        assert_eq!(hotspot, (0, 0));
        // Every pixel is fully black, fully white or clear.
        for pixel in pixels.chunks(4) {
            assert!(matches!(
                pixel,
                [0, 0, 0, 0] | [0, 0, 0, 255] | [255, 255, 255, 255]
            ));
        }

        let (_, size, hotspot) = image("ns-resize", 72);
        assert_eq!(size, (11 * 3, 23 * 3));
        assert_eq!(hotspot, (5 * 3, 11 * 3));
    }
}

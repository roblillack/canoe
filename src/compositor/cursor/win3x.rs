//! Canoe's own cursor set, in the style of Windows 3.x: one-bit pixel art,
//! a white arrow and pointing hand outlined in black and black
//! double-headed arrows for resizing. Chosen with `xcursor_theme = "canoe-win3x"`; needs no cursor
//! theme installed. Also drawn when no cursor theme loads at all.

use super::bitmap::{factor, Art, Bitmap};
use super::CursorImage;

/// The size the art is drawn for: at this size or less it is shown at one
/// pixel per pixel, at twice this size at two, and so on.
const NATIVE_SIZE: u32 = 24;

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

/// The pointing hand Windows Help showed over links, for links here too.
const HAND: Art = Art {
    rows: &[
        "     ##",
        "    #..#",
        "    #..#",
        "    #..#",
        "    #..#",
        "    #..###",
        "    #..#..###",
        "    #..#..#..##",
        "    #..#..#..#.#",
        " ## #..#..#..#.#",
        "#..##..#..#..#.#",
        "#...#..........#",
        " #..#..........#",
        " #.............#",
        "  #............#",
        "  #...........#",
        "   #..........#",
        "   #.........#",
        "    #........#",
        "    #........#",
        "    ##########",
    ],
    hotspot: (5, 0),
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
    Hand,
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
/// names. Windows 3.x had no help and no forbidden cursor, so those and
/// anything else unknown get the arrow.
fn shape(name: &str) -> Shape {
    match name {
        "pointer" | "hand" | "hand1" | "hand2" | "pointing_hand" => Shape::Hand,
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

/// The bitmap drawn for `shape`, made at compile time.
fn bitmap(shape: Shape) -> &'static Bitmap {
    match shape {
        Shape::Arrow => &const { Bitmap::from_art(&ARROW) },
        Shape::Hand => &const { Bitmap::from_art(&HAND) },
        Shape::SizeNs => &const { Bitmap::from_art(&SIZE_NS) },
        Shape::SizeWe => &const { Bitmap::from_art(&SIZE_NS).transposed() },
        Shape::SizeNwse => &const { Bitmap::from_art(&SIZE_NWSE) },
        Shape::SizeNesw => &const { Bitmap::from_art(&SIZE_NWSE).mirrored() },
        Shape::SizeAll => &const { Bitmap::from_art(&SIZE_ALL) },
        Shape::IBeam => &const { Bitmap::from_art(&IBEAM) },
        Shape::Cross => &const { Bitmap::from_art(&CROSS) },
        Shape::Wait => &const { Bitmap::from_art(&HOURGLASS) },
    }
}

/// Cursor `name` for a cursor `target` pixels big.
pub(super) fn image(name: &str, target: u32) -> CursorImage {
    bitmap(shape(name)).image(factor(NATIVE_SIZE, target))
}

#[cfg(test)]
mod tests {
    use super::super::bitmap::{neighbors, Pixel};
    use super::*;

    const ALL: &[Shape] = &[
        Shape::Arrow,
        Shape::Hand,
        Shape::SizeNs,
        Shape::SizeWe,
        Shape::SizeNwse,
        Shape::SizeNesw,
        Shape::SizeAll,
        Shape::IBeam,
        Shape::Cross,
        Shape::Wait,
    ];

    #[test]
    fn test_hotspots_are_on_the_cursor() {
        for &shape in ALL {
            let bitmap = bitmap(shape);
            let (x, y) = bitmap.hotspot;
            assert_ne!(
                bitmap.at(x, y),
                Pixel::Clear,
                "{shape:?} hotspot {x},{y}:\n{}",
                bitmap.draw()
            );
        }
    }

    #[test]
    fn test_halo_surrounds_black() {
        // The arrow and the hand are outlined in black themselves.
        for &shape in &ALL[2..] {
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
                            bitmap.draw()
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn test_outlines_are_closed() {
        // No white pixel of the arrow or hand touches the clear outside.
        for shape in [Shape::Arrow, Shape::Hand] {
            let bitmap = bitmap(shape);
            for y in 0..bitmap.height {
                for x in 0..bitmap.width {
                    if bitmap.at(x, y) != Pixel::White {
                        continue;
                    }
                    for (nx, ny) in neighbors(x, y) {
                        assert_ne!(
                            bitmap.at(nx, ny),
                            Pixel::Clear,
                            "{shape:?} at {x},{y}:\n{}",
                            bitmap.draw()
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn test_resize_arrows_are_symmetric() {
        let ns = bitmap(Shape::SizeNs);
        assert_eq!(ns.transposed().draw(), bitmap(Shape::SizeWe).draw());
        for shape in [
            Shape::SizeNs,
            Shape::SizeWe,
            Shape::SizeNwse,
            Shape::SizeNesw,
        ] {
            let bitmap = bitmap(shape);
            // Turned by half a circle, a double-headed arrow is itself.
            let (w, h) = (bitmap.width, bitmap.height);
            let turned = |x, y| bitmap.at(w - 1 - x, h - 1 - y);
            let same = (0..h).all(|y| (0..w).all(|x| bitmap.at(x, y) == turned(x, y)));
            assert!(same, "{shape:?}:\n{}", bitmap.draw());
        }
    }

    #[test]
    fn test_names() {
        assert_eq!(shape("default"), Shape::Arrow);
        assert_eq!(shape("pointer"), Shape::Hand);
        assert_eq!(shape("hand2"), Shape::Hand);
        assert_eq!(shape("help"), Shape::Arrow);
        assert_eq!(shape("se-resize"), Shape::SizeNwse);
        assert_eq!(shape("top_right_corner"), Shape::SizeNesw);
        assert_eq!(shape("sb_h_double_arrow"), Shape::SizeWe);
        assert_eq!(shape("text"), Shape::IBeam);
    }

    #[test]
    fn test_scales_by_whole_pixels() {
        let arrow = image("default", 24);
        assert_eq!(arrow.size, (13, 22));
        assert_eq!(arrow.hotspot, (0, 0));
        assert_eq!(arrow.pixels.len(), 13 * 22 * 4);

        let arrow = image("default", 48);
        assert_eq!(arrow.size, (26, 44));
        assert_eq!(arrow.hotspot, (0, 0));
        // Every pixel is fully black, fully white or clear.
        for pixel in arrow.pixels.chunks(4) {
            assert!(matches!(
                pixel,
                [0, 0, 0, 0] | [0, 0, 0, 255] | [255, 255, 255, 255]
            ));
        }

        let resize = image("ns-resize", 72);
        assert_eq!(resize.size, (11 * 3, 23 * 3));
        assert_eq!(resize.hotspot, (5 * 3, 11 * 3));
    }
}

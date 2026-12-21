//! Canoe's own cursor set, in the style of Windows 3.x: one-bit pixel art,
//! a white arrow and pointing hand outlined in black and black
//! double-headed arrows for resizing. Where Windows 3.x had no cursor for
//! something, the shape follows Windows 95, drawn the same way. Chosen with `xcursor_theme = "canoe-win3x"`; needs no cursor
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

/// An open hand, for what can be grabbed and dragged.
const OPEN_HAND: Art = Art {
    rows: &[
        "       ##",
        "    ###..###",
        "   #..#..#..#",
        "   #..#..#..##",
        "   #..#..#..#.#",
        "   #..#..#..#.#",
        "   #..#..#..#.#",
        " ###..#..#..#.#",
        "#..#..#..#..#.#",
        "#..#..#..#..#.#",
        "#..#..........#",
        "#.............#",
        " #............#",
        "  #...........#",
        "   #.........#",
        "    #........#",
        "    #........#",
        "    ##########",
    ],
    hotspot: (8, 10),
    halo: false,
};

/// The hand closed, while dragging what it grabbed.
const CLOSED_HAND: Art = Art {
    rows: &[
        "    ## ## ##",
        "   #..#..#..##",
        " ###..#..#..#.#",
        "#..#..#..#..#.#",
        "#..#..........#",
        "#.............#",
        " #............#",
        "  #...........#",
        "   #.........#",
        "    #........#",
        "    ##########",
    ],
    hotspot: (8, 5),
    halo: false,
};

/// The small hourglass beside the arrow while a program works in the
/// background.
const PROGRESS_BADGE: Art = Art {
    rows: &[
        "#########",
        "#########",
        " #.....#",
        " #.###.#",
        "  #.#.#",
        "   #.#",
        "   #.#",
        "  #...#",
        " #..#..#",
        " #.###.#",
        "#########",
        "#########",
    ],
    hotspot: (0, 0),
    halo: false,
};

/// Where a click or a drop is not allowed.
const NOT_ALLOWED: Art = Art {
    rows: &[
        "      #####",
        "    #########",
        "   ###########",
        "  ####.....####",
        " #####......####",
        " ######......###",
        "###..###......###",
        "###...###.....###",
        "###....###....###",
        "###.....###...###",
        "###......###..###",
        " ###......######",
        " ####......#####",
        "  ####.....####",
        "   ###########",
        "    #########",
        "      #####",
    ],
    hotspot: (8, 8),
    halo: true,
};

/// The plus in a box below the arrow, for dropping a copy.
const COPY_BADGE: Art = Art {
    rows: &[
        "#########",
        "#.......#",
        "#...#...#",
        "#...#...#",
        "#.#####.#",
        "#...#...#",
        "#...#...#",
        "#.......#",
        "#########",
    ],
    hotspot: (0, 0),
    halo: false,
};

/// The arrow in a box below the arrow, for dropping a link.
const ALIAS_BADGE: Art = Art {
    rows: &[
        "#########",
        "#.......#",
        "#..####.#",
        "#....##.#",
        "#...#.#.#",
        "#..#..#.#",
        "#.#.....#",
        "#.......#",
        "#########",
    ],
    hotspot: (0, 0),
    halo: false,
};

/// The question mark beside the arrow, for help.
// Its rows are all short, which rustfmt would pack onto shared lines.
#[rustfmt::skip]
const HELP_BADGE: Art = Art {
    rows: &[
        " #####",
        "##   ##",
        "##   ##",
        "     ##",
        "    ##",
        "   ##",
        "   ##",
        "",
        "   ##",
        "   ##",
    ],
    hotspot: (0, 0),
    halo: true,
};

/// A magnifying glass, for zooming in.
const ZOOM_IN: Art = Art {
    rows: &[
        "    #####",
        "  #########",
        " ###.....###",
        " ##...#...##",
        "##....#....##",
        "##....#....##",
        "##.#######.##",
        "##....#....##",
        "##....#....##",
        " ##...#...##",
        " ###.....###",
        "  ###########",
        "    #####  ###",
        "            ###",
        "             ###",
        "              ##",
    ],
    hotspot: (6, 6),
    halo: true,
};

/// A magnifying glass, for zooming out.
const ZOOM_OUT: Art = Art {
    rows: &[
        "    #####",
        "  #########",
        " ###.....###",
        " ##.......##",
        "##.........##",
        "##.........##",
        "##.#######.##",
        "##.........##",
        "##.........##",
        " ##.......##",
        " ###.....###",
        "  ###########",
        "    #####  ###",
        "            ###",
        "             ###",
        "              ##",
    ],
    hotspot: (6, 6),
    halo: true,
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

/// A divider between columns, moved left and right; turned on its side for
/// one between rows.
const SPLIT_WE: Art = Art {
    rows: &[
        "         # #",
        "         # #",
        "         # #",
        "         # #",
        "    #    # #    #",
        "   ##    # #    ##",
        "  ###    # #    ###",
        " ####    # #    ####",
        "########## ##########",
        " ####    # #    ####",
        "  ###    # #    ###",
        "   ##    # #    ##",
        "    #    # #    #",
        "         # #",
        "         # #",
        "         # #",
        "         # #",
    ],
    hotspot: (10, 8),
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
    VerticalIBeam,
    Cross,
    Wait,
    Progress,
    NotAllowed,
    Grab,
    Grabbing,
    Help,
    Copy,
    Alias,
    ZoomIn,
    ZoomOut,
    ColResize,
    RowResize,
}

/// The shape drawn for cursor `name`, a CSS name or one of the older X11
/// names. Names without a shape of their own get the arrow.
fn shape(name: &str) -> Shape {
    match name {
        "pointer" | "hand" | "hand1" | "hand2" | "pointing_hand" => Shape::Hand,
        "n-resize" | "s-resize" | "ns-resize" | "top_side" | "bottom_side"
        | "sb_v_double_arrow" => Shape::SizeNs,
        "e-resize" | "w-resize" | "ew-resize" | "left_side" | "right_side"
        | "sb_h_double_arrow" => Shape::SizeWe,
        "col-resize" => Shape::ColResize,
        "row-resize" => Shape::RowResize,
        "nw-resize" | "se-resize" | "nwse-resize" | "top_left_corner" | "bottom_right_corner" => {
            Shape::SizeNwse
        }
        "ne-resize" | "sw-resize" | "nesw-resize" | "top_right_corner" | "bottom_left_corner" => {
            Shape::SizeNesw
        }
        "all-scroll" | "all-resize" | "move" | "dnd-move" | "fleur" => Shape::SizeAll,
        "grab" | "openhand" => Shape::Grab,
        "grabbing" | "closedhand" => Shape::Grabbing,
        "help" | "question_arrow" | "whats_this" | "left_ptr_help" => Shape::Help,
        "copy" | "dnd-copy" => Shape::Copy,
        "alias" | "dnd-link" | "link" => Shape::Alias,
        "zoom-in" => Shape::ZoomIn,
        "zoom-out" => Shape::ZoomOut,
        "text" | "xterm" => Shape::IBeam,
        "vertical-text" => Shape::VerticalIBeam,
        "crosshair" | "cell" | "cross" | "tcross" => Shape::Cross,
        "wait" | "watch" => Shape::Wait,
        "progress" | "left_ptr_watch" | "half-busy" => Shape::Progress,
        "not-allowed" | "no-drop" | "dnd-no-drop" | "forbidden" | "crossed_circle" | "circle" => {
            Shape::NotAllowed
        }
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
        Shape::VerticalIBeam => &const { Bitmap::from_art(&IBEAM).transposed() },
        Shape::Cross => &const { Bitmap::from_art(&CROSS) },
        Shape::Wait => &const { Bitmap::from_art(&HOURGLASS) },
        Shape::Progress => &const { badged(&PROGRESS_BADGE, (13, 10)) },
        Shape::NotAllowed => &const { Bitmap::from_art(&NOT_ALLOWED) },
        Shape::Grab => &const { Bitmap::from_art(&OPEN_HAND) },
        Shape::Grabbing => &const { Bitmap::from_art(&CLOSED_HAND) },
        Shape::Help => &const { badged(&HELP_BADGE, (12, 0)) },
        Shape::Copy => &const { badged(&COPY_BADGE, (12, 14)) },
        Shape::Alias => &const { badged(&ALIAS_BADGE, (12, 14)) },
        Shape::ZoomIn => &const { Bitmap::from_art(&ZOOM_IN) },
        Shape::ZoomOut => &const { Bitmap::from_art(&ZOOM_OUT) },
        Shape::ColResize => &const { Bitmap::from_art(&SPLIT_WE) },
        Shape::RowResize => &const { Bitmap::from_art(&SPLIT_WE).transposed() },
    }
}

/// The arrow with `badge` beneath it, the badge's top left corner at `at`.
const fn badged(badge: &Art, at: (i32, i32)) -> Bitmap {
    Bitmap::from_art(&ARROW).with_badge(&Bitmap::from_art(badge), at)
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
        Shape::VerticalIBeam,
        Shape::Cross,
        Shape::Wait,
        Shape::Progress,
        Shape::NotAllowed,
        Shape::Grab,
        Shape::Grabbing,
        Shape::Help,
        Shape::Copy,
        Shape::Alias,
        Shape::ZoomIn,
        Shape::ZoomOut,
        Shape::ColResize,
        Shape::RowResize,
    ];

    /// The arrow with a badge beside it.
    const BADGED: &[Shape] = &[Shape::Progress, Shape::Help, Shape::Copy, Shape::Alias];

    /// Every piece of art.
    const ARTS: &[(&str, &Art)] = &[
        ("ARROW", &ARROW),
        ("HAND", &HAND),
        ("OPEN_HAND", &OPEN_HAND),
        ("CLOSED_HAND", &CLOSED_HAND),
        ("PROGRESS_BADGE", &PROGRESS_BADGE),
        ("HELP_BADGE", &HELP_BADGE),
        ("COPY_BADGE", &COPY_BADGE),
        ("ALIAS_BADGE", &ALIAS_BADGE),
        ("SIZE_NS", &SIZE_NS),
        ("SPLIT_WE", &SPLIT_WE),
        ("SIZE_NWSE", &SIZE_NWSE),
        ("SIZE_ALL", &SIZE_ALL),
        ("IBEAM", &IBEAM),
        ("CROSS", &CROSS),
        ("HOURGLASS", &HOURGLASS),
        ("NOT_ALLOWED", &NOT_ALLOWED),
        ("ZOOM_IN", &ZOOM_IN),
        ("ZOOM_OUT", &ZOOM_OUT),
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
        for (name, art) in ARTS.iter().filter(|(_, art)| art.halo) {
            let bitmap = Bitmap::from_art(art);
            for y in 0..bitmap.height {
                for x in 0..bitmap.width {
                    if bitmap.at(x, y) != Pixel::Black {
                        continue;
                    }
                    for (nx, ny) in neighbors(x, y) {
                        assert_ne!(
                            bitmap.at(nx, ny),
                            Pixel::Clear,
                            "{name} at {x},{y}:\n{}",
                            bitmap.draw()
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn test_outlines_are_closed() {
        // Art without a halo is white outlined in black: no white pixel
        // touches the clear outside.
        for (name, art) in ARTS.iter().filter(|(_, art)| !art.halo) {
            let bitmap = Bitmap::from_art(art);
            for y in 0..bitmap.height {
                for x in 0..bitmap.width {
                    if bitmap.at(x, y) != Pixel::White {
                        continue;
                    }
                    for (nx, ny) in neighbors(x, y) {
                        assert_ne!(
                            bitmap.at(nx, ny),
                            Pixel::Clear,
                            "{name} at {x},{y}:\n{}",
                            bitmap.draw()
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn test_badges_leave_the_arrow_whole() {
        let arrow = Bitmap::from_art(&ARROW);
        for &shape in BADGED {
            let bitmap = bitmap(shape);
            assert_eq!(bitmap.hotspot, arrow.hotspot);
            for y in 0..arrow.height {
                for x in 0..arrow.width {
                    if arrow.at(x, y) != Pixel::Clear {
                        assert_eq!(
                            bitmap.at(x, y),
                            arrow.at(x, y),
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
            Shape::ColResize,
            Shape::RowResize,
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
        assert_eq!(shape("context-menu"), Shape::Arrow);
        assert_eq!(shape("se-resize"), Shape::SizeNwse);
        assert_eq!(shape("top_right_corner"), Shape::SizeNesw);
        assert_eq!(shape("sb_h_double_arrow"), Shape::SizeWe);
        assert_eq!(shape("text"), Shape::IBeam);
        assert_eq!(shape("vertical-text"), Shape::VerticalIBeam);
        assert_eq!(shape("wait"), Shape::Wait);
        assert_eq!(shape("progress"), Shape::Progress);
        assert_eq!(shape("not-allowed"), Shape::NotAllowed);
        assert_eq!(shape("dnd-no-drop"), Shape::NotAllowed);
        assert_eq!(shape("grab"), Shape::Grab);
        assert_eq!(shape("grabbing"), Shape::Grabbing);
        assert_eq!(shape("move"), Shape::SizeAll);
        assert_eq!(shape("help"), Shape::Help);
        assert_eq!(shape("dnd-copy"), Shape::Copy);
        assert_eq!(shape("alias"), Shape::Alias);
        assert_eq!(shape("zoom-in"), Shape::ZoomIn);
        assert_eq!(shape("zoom-out"), Shape::ZoomOut);
        assert_eq!(shape("col-resize"), Shape::ColResize);
        assert_eq!(shape("row-resize"), Shape::RowResize);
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

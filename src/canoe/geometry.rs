//! Rectangles in logical or device pixels

use crate::wm::Edges;

/// A rectangle: where it starts, and its size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    /// Whether (`px`, `py`) is in the rect. Its right and bottom edges
    /// are just outside it.
    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.x + self.width && py >= self.y && py < self.y + self.height
    }

    /// The x of the rect's right edge, just past its last column.
    pub fn right(&self) -> i32 {
        self.x + self.width
    }

    /// The y of the rect's bottom edge, just past its last row.
    pub fn bottom(&self) -> i32 {
        self.y + self.height
    }

    /// The rect from (`x0`, `y0`) up to, not including, (`x1`, `y1`).
    pub fn from_edges(x0: i32, y0: i32, x1: i32, y1: i32) -> Rect {
        Rect {
            x: x0,
            y: y0,
            width: (x1 - x0).max(0),
            height: (y1 - y0).max(0),
        }
    }

    /// Moved by `dx`, `dy`.
    pub fn translate(&self, dx: i32, dy: i32) -> Rect {
        Rect {
            x: self.x + dx,
            y: self.y + dy,
            ..*self
        }
    }

    /// Grown by `(left, top, right, bottom)`, a distance for each side.
    pub fn grow_by(&self, (left, top, right, bottom): (i32, i32, i32, i32)) -> Rect {
        Rect::from_edges(
            self.x - left,
            self.y - top,
            self.right() + right,
            self.bottom() + bottom,
        )
    }

    /// Shrunk by `(left, top, right, bottom)`, a distance for each side.
    pub fn shrink_by(&self, (left, top, right, bottom): (i32, i32, i32, i32)) -> Rect {
        self.grow_by((-left, -top, -right, -bottom))
    }

    /// This rect, with each edge in `edges` moved to that edge of `outer`.
    pub fn grow_to(&self, outer: &Rect, edges: Edges) -> Rect {
        let side = |edge, own, far| if edges.contains(edge) { far } else { own };
        Rect::from_edges(
            side(Edges::Left, self.x, outer.x),
            side(Edges::Top, self.y, outer.y),
            side(Edges::Right, self.right(), outer.right()),
            side(Edges::Bottom, self.bottom(), outer.bottom()),
        )
    }

    /// Shrunk by `n` on every side; grown for a negative `n`.
    pub fn inset(&self, n: i32) -> Rect {
        Rect {
            x: self.x + n,
            y: self.y + n,
            width: (self.width - 2 * n).max(0),
            height: (self.height - 2 * n).max(0),
        }
    }
}

impl From<(i32, i32, i32, i32)> for Rect {
    /// The rect `(x, y, width, height)`.
    fn from((x, y, width, height): (i32, i32, i32, i32)) -> Self {
        Rect {
            x,
            y,
            width,
            height,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect {
        x: 0,
        y: 30,
        width: 1920,
        height: 1050,
    };
    const RECT: Rect = Rect {
        x: 100,
        y: 200,
        width: 400,
        height: 300,
    };

    #[test]
    fn grow_to_moves_only_the_given_edges() {
        let grown = |edges| RECT.grow_to(&AREA, edges);
        assert_eq!(grown(Edges::Top), Rect::from((100, 30, 400, 470)));
        assert_eq!(grown(Edges::Bottom), Rect::from((100, 200, 400, 880)));
        assert_eq!(grown(Edges::Left), Rect::from((0, 200, 500, 300)));
        assert_eq!(grown(Edges::Right), Rect::from((100, 200, 1820, 300)));
        // A corner moves both of its edges.
        assert_eq!(
            grown(Edges::Top | Edges::Left),
            Rect::from((0, 30, 500, 470))
        );
    }

    #[test]
    fn grow_to_brings_an_edge_past_the_outer_rect_back_to_it() {
        let rect = Rect::from((-200, 100, 400, 300));
        assert_eq!(
            rect.grow_to(&AREA, Edges::Left),
            Rect::from((0, 100, 200, 300))
        );
    }

    #[test]
    fn grow_by_and_shrink_by_move_each_side_by_its_own_distance() {
        let insets = (2, 24, 2, 2);
        let frame = RECT.grow_by(insets);
        assert_eq!(frame, Rect::from((98, 176, 404, 326)));
        assert_eq!(frame.shrink_by(insets), RECT);
    }
}

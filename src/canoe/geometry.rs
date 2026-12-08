//! Rectangles, and the spans they cover, in logical or device pixels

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

    /// The columns the rect covers, from its left edge to its right.
    pub fn columns(&self) -> Span {
        Span {
            start: self.x,
            end: self.right(),
        }
    }

    /// The rows the rect covers, from its top edge to its bottom.
    pub fn rows(&self) -> Span {
        Span {
            start: self.y,
            end: self.bottom(),
        }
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

    /// This rect, with each edge in `edges` moved by `(dx, dy)`: its left
    /// and right edges by `dx`, and its top and bottom edges by `dy`.
    pub fn drag(&self, edges: Edges, (dx, dy): (i32, i32)) -> Rect {
        let moved = |edge, at, d| if edges.contains(edge) { at + d } else { at };
        Rect::from_edges(
            moved(Edges::Left, self.x, dx),
            moved(Edges::Top, self.y, dy),
            moved(Edges::Right, self.right(), dx),
            moved(Edges::Bottom, self.bottom(), dy),
        )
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

/// A stretch of one axis, from `start` up to, not including, `end`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub start: i32,
    pub end: i32,
}

impl Span {
    /// Whether the two spans share some of the axis. Touching isn't enough.
    pub fn overlaps(&self, other: &Span) -> bool {
        self.start < other.end && other.start < self.end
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
    fn grow_by_and_shrink_by_move_each_side_by_its_own_distance() {
        let insets = (2, 24, 2, 2);
        let frame = RECT.grow_by(insets);
        assert_eq!(frame, Rect::from((98, 176, 404, 326)));
        assert_eq!(frame.shrink_by(insets), RECT);
    }

    #[test]
    fn columns_and_rows_are_the_spans_a_rect_covers() {
        let rect = Rect::from((100, 200, 400, 300));
        assert_eq!(
            rect.columns(),
            Span {
                start: 100,
                end: 500
            }
        );
        assert_eq!(
            rect.rows(),
            Span {
                start: 200,
                end: 500
            }
        );
    }

    #[test]
    fn spans_overlap_when_they_share_some_of_the_axis() {
        let span = |start, end| Span { start, end };
        assert!(span(0, 10).overlaps(&span(9, 20)));
        assert!(span(0, 30).overlaps(&span(10, 20)));
        assert!(!span(0, 10).overlaps(&span(10, 20)));
        assert!(!span(10, 20).overlaps(&span(0, 10)));
    }

    #[test]
    fn drag_moves_only_the_given_edges() {
        let rect = Rect::from((100, 200, 400, 300));
        let dragged = |edges| rect.drag(edges, (10, -20));
        assert_eq!(dragged(Edges::all()), Rect::from((110, 180, 400, 300)));
        assert_eq!(dragged(Edges::Right), Rect::from((100, 200, 410, 300)));
        assert_eq!(
            dragged(Edges::Top | Edges::Left),
            Rect::from((110, 180, 390, 320))
        );
    }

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
}

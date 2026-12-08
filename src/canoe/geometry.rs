//! Rectangles in logical or device pixels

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

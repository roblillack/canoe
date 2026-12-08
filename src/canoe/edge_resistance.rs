//! Edge resistance for moving and resizing windows.
//!
//! When a window edge reaches the edge of an output, it stops there.
//! Once the pointer has gone more than the resistance distance further,
//! the window edge moves on. The edges of the area left free by bars work
//! the same way.
//!
//! A move drags all four edges of the window. A resize drags only the
//! edges that were grabbed.
//!
//! A window edge only stops at an output edge that faces the same way:
//! left at left, right at right, and so on. This means:
//!
//! - A window moved from one output to the next stops twice: once as it
//!   leaves the first output, and again once it is all on the second.
//! - Pulling a window back from an edge it rests against isn't resisted.
//! - A window that is partly off-screen stops at the screen edge on its way
//!   back.

use crate::wm::Edges;
use std::num::NonZero;

/// Applies edge resistance to a move or resize.
///
/// `frame` is the window's frame `(x, y, width, height)` when the operation
/// began, and `(dx, dy)` is how far the pointer has moved since then.
/// `edges` says which edges of the frame move with the pointer. `areas` are
/// the rectangles whose edges resist.
///
/// Returns how far the window should move. An edge that crosses an area
/// edge and ends up at most `distance` past it stays on it instead.
/// With no `distance`, edge resistance is off and `(dx, dy)` comes back.
pub fn resist(
    frame: (i32, i32, i32, i32),
    edges: Edges,
    (dx, dy): (i32, i32),
    areas: impl IntoIterator<Item = (i32, i32, i32, i32)>,
    distance: Option<NonZero<u32>>,
) -> (i32, i32) {
    let Some(distance) = distance else {
        return (dx, dy);
    };
    let distance = i32::try_from(distance.get()).unwrap_or(i32::MAX);
    let frame = Frame::new(frame, edges, (dx, dy));
    let hold = areas
        .into_iter()
        .map(|area| frame.hold(area, distance))
        .fold(Hold::default(), Hold::first_crossed);
    (dx + hold.x.unwrap_or(0), dy + hold.y.unwrap_or(0))
}

/// A frame as the pointer drags it: each edge goes from where it was when
/// the operation began to where it would be without edge resistance.
struct Frame {
    x: Axis,
    y: Axis,
}

impl Frame {
    /// The frame `(x, y, width, height)`, with the dragged `edges` moved by
    /// `(dx, dy)`.
    fn new(
        (x, y, width, height): (i32, i32, i32, i32),
        edges: Edges,
        (dx, dy): (i32, i32),
    ) -> Self {
        let dragged = |edge| edges.contains(edge);
        Frame {
            x: Axis {
                low: Edge::new(x, dx, dragged(Edges::Left)),
                high: Edge::new(x + width, dx, dragged(Edges::Right)),
            },
            y: Axis {
                low: Edge::new(y, dy, dragged(Edges::Top)),
                high: Edge::new(y + height, dy, dragged(Edges::Bottom)),
            },
        }
    }

    /// How far `area` holds the frame back on each axis.
    fn hold(&self, area: (i32, i32, i32, i32), distance: i32) -> Hold {
        let (columns, rows) = (x_span(area), y_span(area));
        // An area only holds the left and right edges if it shares some of
        // the frame's height, and the top and bottom edges if it shares some
        // of its width.
        let shares_height = overlaps(rows, self.y.span());
        let shares_width = overlaps(columns, self.x.span());
        Hold {
            x: self.x.hold(columns, distance).filter(|_| shares_height),
            y: self.y.hold(rows, distance).filter(|_| shares_width),
        }
    }
}

/// One axis of a frame: its low edge (left or top) and its high edge (right
/// or bottom).
struct Axis {
    low: Edge,
    high: Edge,
}

impl Axis {
    /// The span `(start, end)` the frame would cover on this axis without
    /// edge resistance.
    fn span(&self) -> (i32, i32) {
        (self.low.to, self.high.to)
    }

    /// How far an area holds the frame back on this axis, given the area's
    /// span `(start, end)` on it.
    ///
    /// The low edge stops at `start`, and the high edge at `end`. An edge
    /// more than `distance` past goes on.
    fn hold(&self, (start, end): (i32, i32), distance: i32) -> Option<i32> {
        let within = |back: &i32| back.abs() <= distance;
        first_crossed(
            self.low.back_to_start(start).filter(within),
            self.high.back_to_end(end).filter(within),
        )
    }
}

/// How far the frame must come back on each axis to stay on the area edges
/// holding it. `None` on an axis where no area edge holds it.
#[derive(Clone, Copy, Default)]
struct Hold {
    x: Option<i32>,
    y: Option<i32>,
}

impl Hold {
    /// On each axis, the hold of the area edge the frame crossed first.
    fn first_crossed(self, other: Hold) -> Hold {
        Hold {
            x: first_crossed(self.x, other.x),
            y: first_crossed(self.y, other.y),
        }
    }
}

/// Of two holds on one axis, the one whose area edge the frame crossed
/// first. That is the one its edge is furthest past, and it stops the frame.
fn first_crossed(a: Option<i32>, b: Option<i32>) -> Option<i32> {
    a.into_iter().chain(b).max_by_key(|back| back.abs())
}

/// An edge of a frame: where it starts, and where it would end without
/// edge resistance. An edge that isn't dragged ends where it starts.
#[derive(Clone, Copy)]
struct Edge {
    from: i32,
    to: i32,
}

impl Edge {
    /// An edge at `from` that moves by `d` if it is dragged.
    fn new(from: i32, d: i32, dragged: bool) -> Self {
        let to = if dragged { from + d } else { from };
        Self { from, to }
    }

    /// How far a low edge (left or top) must come back to stay on `start`,
    /// the start of an area, if it crosses it. An edge on `start` is inside
    /// the area.
    fn back_to_start(self, start: i32) -> Option<i32> {
        self.back(start, |edge| edge >= start)
    }

    /// How far a high edge (right or bottom) must come back to stay on
    /// `end`, the end of an area, if it crosses it. An edge on `end` is
    /// inside the area.
    fn back_to_end(self, end: i32) -> Option<i32> {
        self.back(end, |edge| edge <= end)
    }

    /// How far this edge must come back to stay on `stop`, if it crosses
    /// it. `inside` says whether a point is on the area's side of `stop`.
    fn back(self, stop: i32, inside: impl Fn(i32) -> bool) -> Option<i32> {
        (inside(self.from) != inside(self.to)).then_some(stop - self.to)
    }
}

/// The horizontal span `(start, end)` of a rectangle `(x, y, width, height)`.
fn x_span((x, _, width, _): (i32, i32, i32, i32)) -> (i32, i32) {
    (x, x + width)
}

/// The vertical span `(start, end)` of a rectangle `(x, y, width, height)`.
fn y_span((_, y, _, height): (i32, i32, i32, i32)) -> (i32, i32) {
    (y, y + height)
}

/// Whether two spans `(start, end)` overlap. Only touching doesn't count.
fn overlaps(a: (i32, i32), b: (i32, i32)) -> bool {
    a.0 < b.1 && b.0 < a.1
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUTPUT: (i32, i32, i32, i32) = (0, 0, 1920, 1080);
    const FRAME: (i32, i32, i32, i32) = (100, 100, 400, 300);
    const D20: Option<NonZero<u32>> = NonZero::new(20);

    fn moved(
        frame: (i32, i32, i32, i32),
        d: (i32, i32),
        areas: &[(i32, i32, i32, i32)],
    ) -> (i32, i32) {
        resist(frame, Edges::all(), d, areas.iter().copied(), D20)
    }

    fn resized(edges: Edges, d: (i32, i32)) -> (i32, i32) {
        resist(FRAME, edges, d, [OUTPUT], D20)
    }

    #[test]
    fn edge_stops_at_output_edge_until_dragged_past() {
        // The left edge reaches x = 0 after 100.
        assert_eq!(moved(FRAME, (-90, 0), &[OUTPUT]), (-90, 0));
        assert_eq!(moved(FRAME, (-100, 0), &[OUTPUT]), (-100, 0));
        assert_eq!(moved(FRAME, (-110, 0), &[OUTPUT]), (-100, 0));
        assert_eq!(moved(FRAME, (-120, 0), &[OUTPUT]), (-100, 0));
        assert_eq!(moved(FRAME, (-121, 0), &[OUTPUT]), (-121, 0));
        // The bottom edge reaches y = 1080 after 680.
        assert_eq!(moved(FRAME, (5, 690), &[OUTPUT]), (5, 680));
    }

    #[test]
    fn edge_flush_with_output_edge_is_held_going_out_but_not_in() {
        let flush = (0, 100, 400, 300);
        assert_eq!(moved(flush, (-15, 0), &[OUTPUT]), (0, 0));
        assert_eq!(moved(flush, (-25, 0), &[OUTPUT]), (-25, 0));
        assert_eq!(moved(flush, (15, 0), &[OUTPUT]), (15, 0));
    }

    #[test]
    fn edge_past_output_edge_stops_on_its_way_back() {
        let off_screen = (-200, 100, 400, 300);
        assert_eq!(moved(off_screen, (190, 0), &[OUTPUT]), (190, 0));
        assert_eq!(moved(off_screen, (210, 0), &[OUTPUT]), (200, 0));
        assert_eq!(moved(off_screen, (221, 0), &[OUTPUT]), (221, 0));
    }

    #[test]
    fn edge_stops_at_bar_and_then_at_output_edge() {
        let usable = (0, 30, 1920, 1050);
        let areas = [OUTPUT, usable];
        // Up to the bar at y = 30, then under it to y = 0.
        assert_eq!(moved(FRAME, (0, -80), &areas), (0, -70));
        assert_eq!(moved(FRAME, (0, -95), &areas), (0, -95));
        assert_eq!(moved(FRAME, (0, -105), &areas), (0, -100));
        assert_eq!(moved(FRAME, (0, -125), &areas), (0, -125));
    }

    #[test]
    fn edges_close_together_hold_one_after_the_other() {
        // A bar 15 high: dragged 20 past its edge is already past the
        // output's, but the bar's edge holds first.
        let areas = [OUTPUT, (0, 15, 1920, 1065)];
        assert_eq!(moved(FRAME, (0, -100), &areas), (0, -85));
        assert_eq!(moved(FRAME, (0, -105), &areas), (0, -85));
        assert_eq!(moved(FRAME, (0, -106), &areas), (0, -100));
        assert_eq!(moved(FRAME, (0, -121), &areas), (0, -121));
    }

    #[test]
    fn window_crossing_to_next_output_stops_leaving_and_arriving() {
        let right = (1920, 0, 1920, 1080);
        let areas = [OUTPUT, right];
        let frame = (1400, 100, 400, 300);
        // The right edge leaves the first output after 120.
        assert_eq!(moved(frame, (130, 0), &areas), (120, 0));
        assert_eq!(moved(frame, (141, 0), &areas), (141, 0));
        // The left edge reaches the second output after 520.
        assert_eq!(moved(frame, (530, 0), &areas), (520, 0));
        assert_eq!(moved(frame, (541, 0), &areas), (541, 0));
    }

    #[test]
    fn window_flush_with_shared_output_edge_pulls_back_freely() {
        let areas = [OUTPUT, (1920, 0, 1920, 1080)];
        let flush_left = (1520, 100, 400, 300);
        assert_eq!(moved(flush_left, (-10, 0), &areas), (-10, 0));
        let flush_right = (1920, 100, 400, 300);
        assert_eq!(moved(flush_right, (10, 0), &areas), (10, 0));
    }

    #[test]
    fn edges_of_areas_beside_the_window_let_it_pass() {
        // An output below and to the right: its left edge, at x = 1920, is
        // not alongside a window near the top.
        let areas = [OUTPUT, (1920, 1080, 1920, 1080)];
        let frame = (1400, 100, 400, 300);
        assert_eq!(moved(frame, (530, 0), &areas), (530, 0));
        // The first output's right edge still holds the right edge.
        assert_eq!(moved(frame, (130, 0), &areas), (120, 0));
    }

    #[test]
    fn resize_holds_only_the_grabbed_edges() {
        // The right edge reaches x = 1920 after 1420; the left edge, not
        // dragged, would have crossed x = 0 at -100.
        assert_eq!(resized(Edges::Right, (1430, 0)), (1420, 0));
        assert_eq!(resized(Edges::Right, (-110, 0)), (-110, 0));
        assert_eq!(resized(Edges::Left, (-110, 0)), (-100, 0));
        // A corner holds each of its edges.
        assert_eq!(
            resized(Edges::Bottom | Edges::Right, (1430, 690)),
            (1420, 680)
        );
    }

    #[test]
    fn no_distance_lets_edges_pass() {
        assert_eq!(
            resist(FRAME, Edges::all(), (-110, 0), [OUTPUT], None),
            (-110, 0)
        );
    }
}

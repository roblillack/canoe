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
//! A window edge only stops on its way out of an output: at an output edge
//! that faces the same way, left at left, right at right, and so on.
//! It never stops on its way in. This means:
//!
//! - A window moved from one output to the next stops once, as it leaves
//!   the first output.
//! - Pulling a window back from an edge it rests against, or from past an
//!   edge, isn't resisted.
//!
//! Each step of a drag goes from where the window was after the step
//! before. So a window edge is never pulled onto an area edge, and one
//! dragged out past a screen edge and back doesn't stop on its way back.

use super::{Rect, Span};
use std::num::NonZero;

/// Applies edge resistance to one step of a move or resize.
///
/// `was` is the window's frame after the step before, and `to` is where
/// the pointer would put it now. `areas` are the rectangles whose edges
/// resist.
///
/// Returns how far `to` must come back on each axis. A window edge that
/// leaves an area and ends up at most `distance` past its edge stays on it
/// instead. With no `distance`, edge resistance is off and nothing has to
/// come back.
pub fn resist(
    was: Rect,
    to: Rect,
    areas: impl IntoIterator<Item = Rect>,
    distance: Option<NonZero<u32>>,
) -> (i32, i32) {
    let Some(distance) = distance else {
        return (0, 0);
    };
    let distance = i32::try_from(distance.get()).unwrap_or(i32::MAX);
    let frame = Frame::new(was, to);
    let hold = areas
        .into_iter()
        .map(|area| frame.hold(area, distance))
        .fold(Hold::default(), Hold::first_crossed);
    (hold.x.unwrap_or(0), hold.y.unwrap_or(0))
}

/// A frame as the pointer drags it: each edge goes from where it was after
/// the last step to where it would be without edge resistance.
struct Frame {
    x: Axis,
    y: Axis,
}

impl Frame {
    /// The frame going from `was` to `to`.
    fn new(was: Rect, to: Rect) -> Self {
        Frame {
            x: Axis::new(was.columns(), to.columns()),
            y: Axis::new(was.rows(), to.rows()),
        }
    }

    /// How far `area` holds the frame back on each axis.
    fn hold(&self, area: Rect, distance: i32) -> Hold {
        let (columns, rows) = (area.columns(), area.rows());
        // An area only holds the left and right edges if it shares some of
        // the frame's height, and the top and bottom edges if it shares some
        // of its width.
        let shares_height = rows.overlaps(&self.y.span());
        let shares_width = columns.overlaps(&self.x.span());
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
    /// The axis of a frame that covered `was` after the last step, and
    /// would cover `to` without edge resistance.
    fn new(was: Span, to: Span) -> Self {
        Axis {
            low: Edge {
                was: was.start,
                to: to.start,
            },
            high: Edge {
                was: was.end,
                to: to.end,
            },
        }
    }

    /// The span the frame would cover on this axis without edge resistance.
    fn span(&self) -> Span {
        Span {
            start: self.low.to,
            end: self.high.to,
        }
    }

    /// How far an area holds the frame back on this axis, given the span
    /// `area` covers on it.
    ///
    /// The low edge stops at the start of `area`, and the high edge at its
    /// end, on their way out of it. An edge more than `distance` past them
    /// goes on.
    fn hold(&self, area: Span, distance: i32) -> Option<i32> {
        let within = |back: &i32| back.abs() <= distance;
        first_crossed(
            self.low.back_to_start(area.start).filter(within),
            self.high.back_to_end(area.end).filter(within),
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

/// An edge of a frame: where it was after the last step, and where it
/// would be now without edge resistance. An edge that isn't dragged is in
/// the same place in both.
#[derive(Clone, Copy)]
struct Edge {
    was: i32,
    to: i32,
}

impl Edge {
    /// How far a low edge (left or top) must come back to stay on `start`,
    /// the start of an area, if it leaves the area there. An edge on
    /// `start` is inside the area.
    fn back_to_start(self, start: i32) -> Option<i32> {
        self.back(start, |at| at >= start)
    }

    /// How far a high edge (right or bottom) must come back to stay on
    /// `end`, the end of an area, if it leaves the area there. An edge on
    /// `end` is inside the area.
    fn back_to_end(self, end: i32) -> Option<i32> {
        self.back(end, |at| at <= end)
    }

    /// How far this edge must come back to stay on `stop`, if it left the
    /// area there since the last step. `inside` says whether a point is
    /// on the area's side of `stop`.
    fn back(self, stop: i32, inside: impl Fn(i32) -> bool) -> Option<i32> {
        (inside(self.was) && !inside(self.to)).then_some(stop - self.to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wm::Edges;

    const OUTPUT: (i32, i32, i32, i32) = (0, 0, 1920, 1080);
    const FRAME: (i32, i32, i32, i32) = (100, 100, 400, 300);
    const D20: Option<NonZero<u32>> = NonZero::new(20);

    /// How far a drag moves the `edges` of `frame` when the pointer has
    /// moved by `d`, after a step that moved them by `last`.
    fn step(
        frame: Rect,
        edges: Edges,
        last: (i32, i32),
        d: (i32, i32),
        areas: impl IntoIterator<Item = Rect>,
    ) -> (i32, i32) {
        let (was, to) = (frame.drag(edges, last), frame.drag(edges, d));
        let (back_x, back_y) = resist(was, to, areas, D20);
        (d.0 + back_x, d.1 + back_y)
    }

    /// A move in one step, from `frame`.
    fn moved(
        frame: (i32, i32, i32, i32),
        d: (i32, i32),
        areas: &[(i32, i32, i32, i32)],
    ) -> (i32, i32) {
        let areas = areas.iter().copied().map(Rect::from);
        step(Rect::from(frame), Edges::all(), (0, 0), d, areas)
    }

    /// A resize of FRAME in one step.
    fn resized(edges: Edges, d: (i32, i32)) -> (i32, i32) {
        step(Rect::from(FRAME), edges, (0, 0), d, [Rect::from(OUTPUT)])
    }

    /// Moves `frame` through each of `steps` of x in turn. Returns how far
    /// it has moved after each.
    fn dragged(frame: Rect, steps: &[i32], areas: &[Rect]) -> Vec<i32> {
        let mut last = (0, 0);
        steps
            .iter()
            .map(|&dx| {
                last = step(frame, Edges::all(), last, (dx, 0), areas.iter().copied());
                last.0
            })
            .collect()
    }

    /// Moves FRAME through each of `steps` of x in turn, with the right
    /// edge of the output 100 past the right edge of the window, at 600.
    /// Returns where the right edge of the window is after each step.
    fn dragged_right(steps: &[i32]) -> Vec<i32> {
        let output = Rect::from((0, 0, 600, 1080));
        let moves = dragged(Rect::from(FRAME), steps, &[output]);
        moves.into_iter().map(|dx| 500 + dx).collect()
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
    fn edge_past_output_edge_comes_back_freely() {
        let off_screen = (-200, 100, 400, 300);
        assert_eq!(moved(off_screen, (190, 0), &[OUTPUT]), (190, 0));
        assert_eq!(moved(off_screen, (210, 0), &[OUTPUT]), (210, 0));
    }

    #[test]
    fn edge_dragged_out_and_back_stops_only_going_out() {
        // Out: held at 600 until 20 past it. Back: not held.
        assert_eq!(
            dragged_right(&[100, 110, 120, 125, 200, 115, 110, 95, 90, 79]),
            [600, 600, 600, 625, 700, 615, 610, 595, 590, 579]
        );
    }

    #[test]
    fn edge_held_on_its_way_out_follows_the_pointer_back() {
        assert_eq!(dragged_right(&[110, 115, 105, 95]), [600, 600, 600, 595]);
    }

    #[test]
    fn edge_brought_back_in_stops_again_going_out() {
        assert_eq!(dragged_right(&[200, 90, 105, 125]), [700, 590, 600, 625]);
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
    fn window_crossing_to_next_output_and_back_stops_once_each_way() {
        let areas = [OUTPUT, (1920, 0, 1920, 1080)].map(Rect::from);
        let frame = Rect::from((1400, 100, 400, 300));
        let there: Vec<i32> = (0..=600).step_by(4).collect();
        let steps: Vec<i32> = there.iter().chain(there.iter().rev()).copied().collect();
        let moves = dragged(frame, &steps, &areas);
        let held: Vec<(i32, i32)> = steps
            .into_iter()
            .zip(moves)
            .filter(|(dx, moved)| dx != moved)
            .collect();
        // There, the right edge leaves the first output at 120. Back, the
        // left edge leaves the second at 520.
        let there_held = [124, 128, 132, 136, 140].map(|dx| (dx, 120));
        let back_held = [516, 512, 508, 504, 500].map(|dx| (dx, 520));
        assert_eq!(held, [&there_held[..], &back_held[..]].concat());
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
        let frame = Rect::from(FRAME);
        let to = frame.translate(-110, 0);
        assert_eq!(resist(frame, to, [Rect::from(OUTPUT)], None), (0, 0));
    }
}

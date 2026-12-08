//! Paints one row of the commit graph into its cell.

use gpui_kit::{App, Bounds, Hsla, PathBuilder, Pixels, Window, canvas, fill, hsla, point, px, size};
use himeko_core::fold::Mark;
use himeko_core::graph::{GraphRow, Half};

/// Horizontal space per lane.
pub const LANE_WIDTH: f32 = 12.;
/// Space left of the first lane.
const PAD: f32 = 6.;
/// A commit's dot, including a 1.5 px ring in the row's color that sets it off from lines.
const NODE_RADIUS: f32 = 5.;
/// A merge: a larger open circle, with a chevron when it can be folded.
const MERGE_RADIUS: f32 = 6.5;
/// Border of a merge's circle and stroke of its chevron.
const MERGE_STROKE: f32 = 2.;
/// Half the width and the height of the arrow a cut lane ends in and picks up again with.
const ARROW: f32 = 3.;

/// Width of a graph cell for `lanes` lanes.
pub fn cell_width(lanes: usize) -> Pixels {
    px(PAD * 2. + LANE_WIDTH * lanes.max(1) as f32)
}

/// The color of lane `index`; lighter on a dark background.
pub fn lane_color(index: usize, dark: bool) -> Hsla {
    const HUES: [f32; 8] = [210., 140., 30., 280., 0., 180., 50., 320.];
    hsla(HUES[index % HUES.len()] / 360., 0.65, if dark { 0.62 } else { 0.5 }, 1.)
}

/// Where the node of `row` is drawn, from the cell's left edge (see [`graph_cell`]).
pub fn node_x(row: &GraphRow, lanes: usize) -> f32 {
    PAD + LANE_WIDTH * row.node.min(lanes.max(1) - 1) as f32 + LANE_WIDTH / 2.
}

/// A canvas element that draws `row` filling its cell, which shows `lanes` lanes (lines to lanes
/// further right leave through the cell's edge); `node_ring` outlines the node so it stands out on
/// the row background. A merge (`mark`) is an open circle; one that can be folded has a chevron:
/// `>` collapsed, `v` expanded.
pub fn graph_cell(row: GraphRow, mark: Mark, lanes: usize, node_ring: Hsla) -> gpui_kit::Canvas<()> {
    canvas(|_, _, _| {}, move |bounds, _, window, cx| paint(&row, mark, lanes, node_ring, bounds, window, cx))
}

fn paint(
    row: &GraphRow,
    mark: Mark,
    lanes: usize,
    node_ring: Hsla,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let dark = crate::style::is_dark(cx);
    let x = |col: usize| bounds.left() + px(PAD + LANE_WIDTH * col as f32 + LANE_WIDTH / 2.);
    let top = bounds.top();
    let mid = bounds.top() + bounds.size.height / 2.;
    let bottom = bounds.bottom();

    let arrow = |window: &mut Window, col: usize, tip: Pixels, color: Hsla| {
        let mut path = PathBuilder::stroke(px(1.6));
        path.move_to(point(x(col) - px(ARROW), tip - px(ARROW)));
        path.line_to(point(x(col), tip));
        path.line_to(point(x(col) + px(ARROW), tip - px(ARROW)));
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    };
    for s in &row.segments {
        let (start, end) = match s.half {
            Half::Top => (point(x(s.from.into()), top), point(x(s.to.into()), mid)),
            Half::Bottom => (point(x(s.from.into()), mid), point(x(s.to.into()), bottom)),
            // A cut lane: it stops short of the bottom edge with an arrow down.
            Half::Park => (point(x(s.from.into()), mid), point(x(s.to.into()), bottom - px(2.))),
            // It picks up again: an arrow down above the node, clear of the node's ring.
            Half::Resume => {
                arrow(window, s.to.into(), mid - px(MERGE_RADIUS + 2.), lane_color(s.color.into(), dark));
                continue;
            }
        };
        let mut path = PathBuilder::stroke(px(1.6));
        path.move_to(start);
        if s.from == s.to {
            path.line_to(end);
        } else {
            // Bend at the end of a lane change: leave vertically from the lane that moves.
            let ctrl = match s.half {
                Half::Top => point(start.x, end.y),
                _ => point(end.x, start.y),
            };
            path.curve_to(end, ctrl);
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, lane_color(s.color.into(), dark));
        }
        if s.half == Half::Park {
            arrow(window, s.to.into(), end.y, lane_color(s.color.into(), dark));
        }
    }

    let color = lane_color(row.node_color, dark);
    if mark != Mark::None {
        let cx_ = bounds.left() + px(node_x(row, lanes));
        let r = px(MERGE_RADIUS);
        let node = Bounds::new(point(cx_ - r, mid - r), size(r * 2., r * 2.));
        window.paint_quad(fill(node, node_ring).corner_radii(r).border_widths(px(MERGE_STROKE)).border_color(color));
        let (a, b, c) = match mark {
            Mark::Collapsed => ((-1.25, -3.), (1.75, 0.), (-1.25, 3.)),
            Mark::Expanded => ((-3., -1.25), (0., 1.75), (3., -1.25)),
            _ => return,
        };
        let at = |(dx, dy): (f32, f32)| point(cx_ + px(dx), mid + px(dy));
        let mut path = PathBuilder::stroke(px(MERGE_STROKE));
        path.move_to(at(a));
        path.line_to(at(b));
        path.line_to(at(c));
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
        return;
    }

    let r = px(NODE_RADIUS);
    let last = lanes.max(1) - 1;
    if row.node <= last {
        let node = Bounds::new(point(x(row.node) - r, mid - r), size(r * 2., r * 2.));
        window.paint_quad(fill(node, color).corner_radii(r).border_widths(px(1.5)).border_color(node_ring));
    } else {
        // The commit's lane is right of the drawn ones (only when a single lane is drawn, as
        // the layout keeps one drawn lane free otherwise): a hollow node in the last lane stands
        // in for it, so every row still shows where its commit is.
        let node = Bounds::new(point(x(last) - r, mid - r), size(r * 2., r * 2.));
        window.paint_quad(fill(node, node_ring).corner_radii(r).border_widths(px(1.5)).border_color(color));
    }
}

//! Lane layout of the commit graph: for each row (commit), the column of its node and the line
//! segments to draw. Each row is drawn on its own, so a virtual list only paints visible rows.

use std::collections::HashMap;

use crate::log::Commit;

/// Which half of a row a segment spans. `Top`: from `from` at the row's top edge to `to` at its
/// center. `Bottom`: from `from` at the center to `to` at the bottom edge. A lane passing by draws
/// both halves with `from == to`.
///
/// A long lane that only passes by can be cut to make room (see [`Layouter::new`]): it ends in a
/// `Park` segment, drawn like `Bottom` with an arrow down at its end, and picks up again as a
/// `Resume` arrow above the node of the commit it led to (`from == to ==` that node).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Half {
    Top,
    Bottom,
    Park,
    Resume,
}

/// 8 bytes: a large history has hundreds of thousands of rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment {
    pub half: Half,
    pub from: u16,
    pub to: u16,
    /// Index into the palette; stays the same along one lane.
    pub color: u16,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GraphRow {
    pub node: usize,
    pub node_color: usize,
    /// Only segments that reach into the drawn lanes (see [`Layouter::new`]).
    pub segments: Vec<Segment>,
    /// Columns this row uses (the graph column's width in lanes).
    pub width: usize,
}

#[derive(Clone)]
struct Lane {
    /// The commit this lane leads to.
    target: String,
    color: usize,
    /// The row that opened it: the lane that has passed by for longest is cut first.
    since: usize,
    /// The row where the line it continues began in this column: of two lanes leading to one
    /// commit, the longer straight line goes on and the other bends into it.
    run: usize,
}

/// Lays out commits one at a time, in topological order (children before parents) as
/// `git log --topo-order` gives them, so a long history can be laid out batch by batch as it is
/// read. Keeps only the lanes that are still open.
#[derive(Clone)]
pub struct Layouter {
    lanes: Vec<Option<Lane>>,
    next_color: usize,
    /// Segments wholly at or right of this column are not kept: they are never drawn.
    visible_lanes: usize,
    /// Commits a cut lane led to, with its color and column: their row shows where it picks up
    /// again, back in that column when it is free.
    parked: HashMap<String, (usize, usize)>,
    /// Rows laid out so far.
    row: usize,
}

impl Layouter {
    /// `visible_lanes`: how many lanes the graph column shows. Each row ends with one of them
    /// free for the next commit, so a new branch never lands right of the drawn lanes: when none
    /// is free, the lane that has only passed by for longest is cut (an arrow down), and picks up
    /// again (an arrow) at the commit it leads to. Branches started long ago from `develop` would
    /// otherwise keep a lane each down to their fork points, far more than fit.
    pub fn new(visible_lanes: usize) -> Self {
        Self {
            lanes: Vec::new(),
            next_color: 0,
            visible_lanes: visible_lanes.min(u16::MAX as usize),
            parked: HashMap::new(),
            row: 0,
        }
    }

    fn new_color(&mut self) -> usize {
        self.next_color += 1;
        self.next_color - 1
    }

    fn keep(&self, segments: &mut Vec<Segment>, half: Half, from: usize, to: usize, color: usize) {
        if from.min(to) < self.visible_lanes {
            let clamp = |c: usize| c.min(u16::MAX as usize) as u16;
            segments.push(Segment { half, from: clamp(from), to: clamp(to), color: (color % 65536) as u16 });
        }
    }

    pub fn push(&mut self, commit: &Commit) -> GraphRow {
        self.push_edges(&commit.id, &commit.parents)
    }

    /// Like [`push`](Self::push), drawing only the edges to `parents` (a folded history leaves
    /// out the edges to hidden commits).
    pub fn push_edges(&mut self, id: &str, parents: &[String]) -> GraphRow {
        let width_before = self.lanes.len();
        let mut segments = Vec::new();

        // The node goes into the first lane leading to it, else back into the column of a lane
        // cut on its way here if that is free (a long line such as `main` keeps its column),
        // else a free lane, else a new one.
        let leading = self.lanes.iter().position(|l| l.as_ref().is_some_and(|l| l.target == id));
        let parked = self.parked.remove(id);
        let free = |c: usize| self.lanes.get(c).is_none_or(Option::is_none);
        let node = leading
            .or_else(|| parked.map(|(_, c)| c).filter(|&c| free(c)))
            .or_else(|| self.lanes.iter().position(Option::is_none))
            .unwrap_or(self.lanes.len());
        let node_color = match leading {
            Some(c) => self.lanes[c].as_ref().map_or(0, |l| l.color),
            None => self.new_color(),
        };
        let node_run = leading.and_then(|c| self.lanes[c].as_ref()).map_or(self.row, |l| l.run);
        if let Some((color, _)) = parked {
            self.keep(&mut segments, Half::Resume, node, node, color);
        }

        // Top half: lanes leading to this commit join the node; every other lane passes by.
        let mut passing = Vec::new();
        let mut joining = Vec::new();
        for (c, lane) in self.lanes.iter_mut().enumerate() {
            let Some(l) = lane else { continue };
            if l.target == id {
                joining.push((c, l.color));
                *lane = None;
            } else {
                passing.push((c, l.color));
            }
        }
        // Top segments in column order, as before: joining and passing lanes interleaved.
        let mut tops: Vec<(usize, usize, usize)> = joining.iter().map(|&(c, color)| (c, node, color)).collect();
        tops.extend(passing.iter().map(|&(c, color)| (c, c, color)));
        tops.sort_by_key(|&(c, ..)| c);
        for (from, to, color) in tops {
            self.keep(&mut segments, Half::Top, from, to, color);
        }
        if node >= self.lanes.len() {
            self.lanes.resize_with(node + 1, || None);
        }

        // Bottom half: one edge per parent. A parent another lane already leads to shares that
        // lane, so branches started from the same commit share one lane down to it instead of
        // running side by side (many short branches off `develop` would otherwise take a lane
        // each). Of the two, the line that has run straight for longer goes on and the other
        // bends into it: `develop` or `main` keeps its column rather than jumping into the lane
        // of a branch started from it. Else the first parent continues in the node's own column
        // and color, and a further parent (a merge) gets a new lane.
        for (i, parent) in parents.iter().enumerate() {
            let existing = self.lanes.iter().position(|l| l.as_ref().is_some_and(|l| &l.target == parent));
            let (column, color) = match existing {
                Some(c) if i == 0 && self.lanes[c].as_ref().is_some_and(|l| l.run > node_run) => {
                    if let Some(lane) = self.lanes[c].take() {
                        self.keep(&mut segments, Half::Bottom, c, node, lane.color);
                    }
                    passing.retain(|&(p, _)| p != c);
                    let lane = Lane { target: parent.clone(), color: node_color, since: self.row, run: node_run };
                    self.lanes[node] = Some(lane);
                    (node, node_color)
                }
                Some(c) => (c, self.lanes[c].as_ref().map_or(0, |l| l.color)),
                None => {
                    let column = if i == 0 {
                        node // free: it was cleared above
                    } else {
                        self.lanes.iter().position(Option::is_none).unwrap_or(self.lanes.len())
                    };
                    let color = if i == 0 { node_color } else { self.new_color() };
                    if column == self.lanes.len() {
                        self.lanes.push(None);
                    }
                    let run = if i == 0 { node_run } else { self.row };
                    self.lanes[column] = Some(Lane { target: parent.clone(), color, since: self.row, run });
                    (column, color)
                }
            };
            self.keep(&mut segments, Half::Bottom, node, column, color);
        }
        for (c, color) in passing {
            self.keep(&mut segments, Half::Bottom, c, c, color);
        }
        let width = width_before.max(self.lanes.len()).max(node + 1);
        self.park(&mut segments);
        segments.shrink_to_fit();

        while self.lanes.last().is_some_and(Option::is_none) {
            self.lanes.pop();
        }
        self.row += 1;
        GraphRow { node, node_color, segments, width }
    }

    /// Cuts lanes at the end of this row so that one drawn lane is free for the next commit (see
    /// [`new`](Self::new)); lanes right of the drawn ones are cut too, as they are never drawn.
    /// A single drawn lane is left as it is: it is the history's own line.
    fn park(&mut self, segments: &mut [Segment]) {
        let visible = self.visible_lanes;
        if visible < 2 {
            return;
        }
        let mut cut = |lanes: &mut Vec<Option<Lane>>, parked: &mut HashMap<String, (usize, usize)>, c: usize| {
            if let Some(lane) = lanes[c].take() {
                parked.entry(lane.target).or_insert((lane.color, c));
                for s in segments.iter_mut().filter(|s| s.half == Half::Bottom && usize::from(s.to) == c) {
                    s.half = Half::Park;
                }
            }
        };
        for c in visible..self.lanes.len() {
            cut(&mut self.lanes, &mut self.parked, c);
        }
        if self.lanes.len() < visible || self.lanes[..visible].iter().any(Option::is_none) {
            return;
        }
        let oldest = (0..visible).min_by_key(|&c| self.lanes[c].as_ref().map_or(usize::MAX, |l| l.since));
        if let Some(c) = oldest {
            cut(&mut self.lanes, &mut self.parked, c);
        }
    }
}

/// Lays out `commits` in one go, every lane kept (see [`Layouter`]).
pub fn layout(commits: &[Commit]) -> Vec<GraphRow> {
    let mut layouter = Layouter::new(usize::MAX);
    commits.iter().map(|c| layouter.push(c)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(id: &str, parents: &[&str]) -> Commit {
        Commit {
            id: id.into(),
            parents: parents.iter().map(|p| p.to_string()).collect(),
            author: String::new(),
            author_email: String::new(),
            time: 0,
            subject: String::new(),
            refs: Vec::new(),
        }
    }

    fn nodes(rows: &[GraphRow]) -> Vec<usize> {
        rows.iter().map(|r| r.node).collect()
    }

    #[test]
    fn linear_history_stays_in_one_column() {
        let rows = layout(&[commit("c", &["b"]), commit("b", &["a"]), commit("a", &[])]);
        assert_eq!(nodes(&rows), [0, 0, 0]);
        assert!(rows.iter().all(|r| r.width == 1));
        assert!(rows[2].segments.iter().all(|s| s.half == Half::Top)); // the root has no parent edge
    }

    #[test]
    fn merge_opens_a_lane_that_joins_again() {
        // m merges c into b; both come from a.
        let rows = layout(&[commit("m", &["b", "c"]), commit("b", &["a"]), commit("c", &["a"]), commit("a", &[])]);
        assert_eq!(nodes(&rows), [0, 0, 1, 0]);
        let bottom = |r: &GraphRow| -> Vec<(u16, u16)> {
            r.segments.iter().filter(|s| s.half == Half::Bottom).map(|s| (s.from, s.to)).collect()
        };
        assert_eq!(bottom(&rows[0]), [(0, 0), (0, 1)]);
        assert_eq!(bottom(&rows[1]), [(0, 0), (1, 1)]); // lane 1 passes by b
        assert_eq!(bottom(&rows[2]), [(1, 0), (0, 0)]); // c joins the lane b already leads to a
        let tops: Vec<_> = rows[3].segments.iter().filter(|s| s.half == Half::Top).map(|s| (s.from, s.to)).collect();
        assert_eq!(tops, [(0, 0)]);
        assert_eq!(rows[3].width, 1);
        assert_ne!(rows[0].segments[1].color, rows[0].segments[0].color);
    }

    #[test]
    fn branches_from_one_commit_share_its_lane() {
        // Four tips started from a: each joins the lane the first one opened, not a lane of its own.
        let rows = layout(&[
            commit("w", &["a"]),
            commit("x", &["a"]),
            commit("y", &["a"]),
            commit("z", &["a"]),
            commit("a", &[]),
        ]);
        assert_eq!(nodes(&rows), [0, 1, 1, 1, 0]);
        assert!(rows.iter().all(|r| r.width <= 2));
        let y: Vec<_> = rows[2].segments.iter().filter(|s| s.half == Half::Bottom).map(|s| (s.from, s.to)).collect();
        assert_eq!(y, [(1, 0), (0, 0)]);
        let tops: Vec<_> = rows[4].segments.iter().filter(|s| s.half == Half::Top).map(|s| (s.from, s.to)).collect();
        assert_eq!(tops, [(0, 0)]);
    }

    #[test]
    fn the_longer_line_goes_on_straight_and_the_other_bends_into_it() {
        // develop: d3 -> d2 -> d1; fix (f1) was started from d1 and shows above d2.
        let rows = layout(&[commit("d3", &["d2"]), commit("f1", &["d1"]), commit("d2", &["d1"]), commit("d1", &[])]);
        assert_eq!(nodes(&rows), [0, 1, 0, 0]); // develop stays in column 0
        assert_eq!(halves(&rows[2], Half::Bottom), [(1, 0), (0, 0)]); // fix's lane bends into it
        assert_eq!(rows[3].width, 1);
        assert_eq!(rows[3].node_color, rows[0].node_color);

        // fix takes a column freed left of develop (t's line ended): develop still goes on.
        let rows = layout(&[
            commit("t1", &["t0"]),
            commit("d3", &["d2"]),
            commit("t0", &[]),
            commit("f1", &["d1"]),
            commit("d2", &["d1"]),
            commit("d1", &[]),
        ]);
        assert_eq!(nodes(&rows), [0, 1, 0, 0, 1, 1]);
        assert_eq!(halves(&rows[4], Half::Bottom), [(0, 1), (1, 1)]);
    }

    fn halves(row: &GraphRow, half: Half) -> Vec<(u16, u16)> {
        row.segments.iter().filter(|s| s.half == half).map(|s| (s.from, s.to)).collect()
    }

    #[test]
    fn long_lanes_are_cut_to_keep_one_drawn_lane_free() {
        // Four tips on four lines that meet one by one: s -> r -> q -> p.
        let commits = [
            commit("w", &["p"]),
            commit("x", &["q"]),
            commit("y", &["r"]),
            commit("z", &["s"]),
            commit("s", &["r"]),
            commit("r", &["q"]),
            commit("q", &["p"]),
            commit("p", &[]),
        ];
        // Every lane kept: four columns.
        assert_eq!(nodes(&layout(&commits)), [0, 1, 2, 3, 3, 2, 1, 0]);

        let mut layouter = Layouter::new(2);
        let rows: Vec<GraphRow> = commits.iter().map(|c| layouter.push(c)).collect();
        assert_eq!(nodes(&rows), [0, 1, 0, 1, 1, 1, 1, 1]);
        assert!(rows.iter().all(|r| r.width <= 2));
        // x takes the second lane, so w's lane down to p, open longest, is cut there; and so on.
        assert_eq!(halves(&rows[1], Half::Park), [(0, 0)]);
        assert_eq!(halves(&rows[2], Half::Park), [(1, 1)]);
        assert_eq!(halves(&rows[3], Half::Park), [(0, 0)]);
        // Each picks up again at the commit it led to.
        for (row, at) in [(5, 1), (6, 1), (7, 1)] {
            assert_eq!(halves(&rows[row], Half::Resume), [(at, at)]);
        }
        assert!(rows[4].segments.iter().all(|s| !matches!(s.half, Half::Park | Half::Resume)));
    }

    /// Every line that leaves a row's bottom edge enters the next row's top edge, and back, in the
    /// `visible` drawn columns.
    fn check_continuity(rows: &[GraphRow], visible: usize) -> Result<(), String> {
        for (i, pair) in rows.windows(2).enumerate() {
            let mut below: Vec<u16> =
                pair[0].segments.iter().filter(|s| s.half == Half::Bottom).map(|s| s.to).collect();
            let mut above: Vec<u16> = pair[1].segments.iter().filter(|s| s.half == Half::Top).map(|s| s.from).collect();
            for edge in [&mut below, &mut above] {
                edge.retain(|&c| usize::from(c) < visible);
                edge.sort_unstable();
                edge.dedup();
            }
            if below != above {
                return Err(format!("rows {i}/{}: bottom edge {below:?}, top edge {above:?}", i + 1));
            }
        }
        Ok(())
    }

    /// Follows the lines leaving each row's node down the rows: they must arrive at exactly the
    /// rows of its `parents` (every lane kept, so nothing is cut).
    fn check_edges(rows: &[GraphRow], parents: &[Vec<usize>]) -> Result<(), String> {
        for (r, row) in rows.iter().enumerate() {
            let mut at: Vec<u16> = row
                .segments
                .iter()
                .filter(|s| s.half == Half::Bottom && usize::from(s.from) == row.node)
                .map(|s| s.to)
                .collect();
            let mut reached = Vec::new();
            for (j, next) in rows.iter().enumerate().skip(r + 1) {
                if at.is_empty() {
                    break;
                }
                let mut mid = Vec::new();
                for s in next.segments.iter().filter(|s| s.half == Half::Top && at.contains(&s.from)) {
                    if usize::from(s.to) == next.node {
                        reached.push(j);
                    } else {
                        mid.push(s.from);
                    }
                }
                at = next
                    .segments
                    .iter()
                    .filter(|s| s.half == Half::Bottom && mid.contains(&s.from))
                    .map(|s| s.to)
                    .collect();
                at.sort_unstable();
                at.dedup();
            }
            reached.sort_unstable();
            reached.dedup();
            let mut want = parents[r].clone();
            want.sort_unstable();
            want.dedup();
            if reached != want {
                return Err(format!("row {r}: lines reach rows {reached:?}, parents are rows {want:?}"));
            }
        }
        Ok(())
    }

    /// A random history: mostly lines of work, some branches, merges of two or three, roots.
    fn random_history(seed: u64, n: usize) -> Vec<Commit> {
        let mut state = seed;
        let mut next = |m: usize| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((state >> 33) as usize) % m.max(1)
        };
        // Built oldest first, each commit's parents among the older ones; reversed at the end.
        let mut parents: Vec<Vec<usize>> = Vec::new();
        for k in 0..n {
            let mut p = Vec::new();
            if k > 0 && next(40) != 0 {
                p.push(if next(4) == 0 { k - 1 - next(k.min(30)) } else { k - 1 });
                for _ in 0..[0, 0, 0, 0, 0, 1, 1, 2][next(8)] {
                    let q = k - 1 - next(k.min(60));
                    if !p.contains(&q) {
                        p.push(q);
                    }
                }
            }
            parents.push(p);
        }
        (0..n)
            .rev()
            .map(|k| Commit {
                parents: parents[k].iter().map(|p| format!("c{p}")).collect(),
                ..commit(&format!("c{k}"), &[])
            })
            .collect()
    }

    fn parent_rows(commits: &[Commit]) -> Vec<Vec<usize>> {
        let row: HashMap<&str, usize> = commits.iter().enumerate().map(|(i, c)| (c.id.as_str(), i)).collect();
        commits.iter().map(|c| c.parents.iter().filter_map(|p| row.get(p.as_str()).copied()).collect()).collect()
    }

    fn check_history(name: &str, commits: &[Commit]) {
        let rows = layout(commits);
        check_continuity(&rows, usize::MAX).unwrap_or_else(|e| panic!("{name}, every lane: {e}"));
        check_edges(&rows, &parent_rows(commits)).unwrap_or_else(|e| panic!("{name}, every lane: {e}"));
        // Folded, as the history shows it: a collapsed merge draws only its first parent's edge.
        let merges: std::collections::HashSet<String> =
            commits.iter().filter(|c| c.parents.len() > 1).map(|c| c.id.clone()).collect();
        for expanded in [Default::default(), merges] {
            let mut folded = crate::fold::FoldedGraph::new(usize::MAX, expanded.clone());
            let shown: Vec<_> = commits.iter().filter_map(|c| folded.push(c.clone())).collect();
            let drawn: Vec<Commit> = shown
                .iter()
                .map(|s| {
                    let keep = if expanded.contains(&s.commit.id) { s.commit.parents.len() } else { 1 };
                    Commit { parents: s.commit.parents.iter().take(keep).cloned().collect(), ..(*s.commit).clone() }
                })
                .collect();
            let rows: Vec<GraphRow> = shown.into_iter().map(|s| s.row).collect();
            let what = if expanded.is_empty() { "collapsed" } else { "expanded" };
            check_continuity(&rows, usize::MAX).unwrap_or_else(|e| panic!("{name}, {what}: {e}"));
            check_edges(&rows, &parent_rows(&drawn)).unwrap_or_else(|e| panic!("{name}, {what}: {e}"));
        }
        for visible in [1, 2, 3, 5, 8] {
            let mut layouter = Layouter::new(visible);
            let rows: Vec<GraphRow> = commits.iter().map(|c| layouter.push(c)).collect();
            check_continuity(&rows, visible).unwrap_or_else(|e| panic!("{name}, {visible} lanes: {e}"));
        }
    }

    #[test]
    fn lines_lead_to_the_parents_in_random_histories() {
        for seed in 0..200 {
            check_history(&format!("seed {seed}"), &random_history(seed, 300));
        }
    }

    /// `HIMEKO_GRAPH_REPOS`: repositories (separated by `;`) whose whole history is checked.
    #[test]
    fn lines_lead_to_the_parents_in_real_histories() {
        let Ok(repos) = std::env::var("HIMEKO_GRAPH_REPOS") else { return };
        for path in repos.split(';').filter(|p| !p.is_empty()) {
            let repo = crate::repo::Repository::open(std::path::Path::new(path)).unwrap();
            let commits = crate::log::load(&repo, None).unwrap();
            check_history(path, &commits);
            eprintln!("{path}: {} commits laid out right", commits.len());
        }
    }

    #[test]
    fn a_single_line_is_never_cut() {
        let commits = [commit("c", &["b"]), commit("b", &["a"]), commit("a", &[])];
        for visible in [1, 2] {
            let mut layouter = Layouter::new(visible);
            let rows: Vec<GraphRow> = commits.iter().map(|c| layouter.push(c)).collect();
            assert!(rows.iter().flat_map(|r| &r.segments).all(|s| matches!(s.half, Half::Top | Half::Bottom)));
        }
    }
}

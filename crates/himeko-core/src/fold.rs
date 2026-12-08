//! Folding merges: a collapsed merge leaves out the edges to its further parents and hides the
//! commits only they bring in, so the history shows each branch as its own line of work.
//!
//! What is shown: every commit a ref points at, and every commit reached from a shown one through
//! its first parent, or through a further parent of an expanded merge. The rest is hidden behind
//! the collapsed merge that leads to it (its *owner*). A collapsed merge whose further parent is
//! shown anyway (another branch reaches it, like `develop` merged into `main` at each release)
//! hides nothing, but its edge is still left out: one lane per such merge would run down to the
//! merged commit, and a long line of release merges would fill the graph with them. Expanding
//! the merge draws the edge.
//!
//! Commits come in topological order (children first), so this is decided one commit at a time as
//! the history is read; only the open frontier is kept besides the commits themselves. What a
//! commit's row shows never depends on commits read after it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::graph::{GraphRow, Layouter};
use crate::log::Commit;

/// How a shown merge can be toggled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mark {
    /// Not a merge.
    #[default]
    None,
    /// Edges to its further parents are left out, with the commits only they lead to; expanding
    /// draws them.
    Collapsed,
    /// Expanded by the user; collapsing leaves those out again.
    Expanded,
}

/// A shown commit and how to draw it.
pub struct Shown {
    pub commit: Arc<Commit>,
    pub row: GraphRow,
    pub mark: Mark,
}

struct Entry {
    commit: Arc<Commit>,
    /// Index of the collapsed merge hiding this commit; `None` when shown.
    owner: Option<usize>,
}

/// Every commit read so far and the folded layout of the shown ones.
pub struct FoldedGraph {
    all: Vec<Entry>,
    /// Commits a shown commit leads to, not reached yet.
    wanted: HashSet<String>,
    /// Commits only hidden commits lead to so far, with the merge hiding them.
    hidden: HashMap<String, usize>,
    /// Merges the user expanded (by id): they survive a reload.
    expanded: HashSet<String>,
    layouter: Layouter,
    visible_lanes: usize,
}

impl FoldedGraph {
    /// `visible_lanes`: see [`Layouter::new`]. Merges in `expanded` start expanded, every other
    /// one collapsed.
    pub fn new(visible_lanes: usize, expanded: HashSet<String>) -> Self {
        Self {
            all: Vec::new(),
            wanted: HashSet::new(),
            hidden: HashMap::new(),
            expanded,
            layouter: Layouter::new(visible_lanes),
            visible_lanes,
        }
    }

    /// Commits read so far, shown or not.
    pub fn len(&self) -> usize {
        self.all.len()
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    /// Adds the next commit in topological order; `Some` when it is shown.
    pub fn push(&mut self, commit: Commit) -> Option<Shown> {
        self.push_shared(Arc::new(commit))
    }

    fn push_shared(&mut self, commit: Arc<Commit>) -> Option<Shown> {
        let index = self.all.len();
        let wanted = self.wanted.remove(&commit.id);
        let owner = self.hidden.remove(&commit.id);
        // A commit nothing leads to is a tip: shown, labeled or not (refs not shown as labels).
        let shown = wanted || !commit.refs.is_empty() || owner.is_none();
        if !shown {
            let owner = owner.unwrap_or(index);
            for p in &commit.parents {
                if !self.wanted.contains(p) {
                    self.hide(p, owner);
                }
            }
            self.all.push(Entry { commit, owner: Some(owner) });
            return None;
        }

        let expanded = self.expanded.contains(&commit.id);
        let mut drawn = Vec::with_capacity(commit.parents.len());
        for (i, p) in commit.parents.iter().enumerate() {
            if i == 0 || expanded {
                self.wanted.insert(p.clone());
                drawn.push(p.clone());
            } else if !self.wanted.contains(p) {
                self.hide(p, index);
            }
        }
        let mark = match (commit.parents.len(), expanded) {
            (0 | 1, _) => Mark::None,
            (_, false) => Mark::Collapsed,
            (_, true) => Mark::Expanded,
        };
        let row = self.layouter.push_edges(&commit.id, &drawn);
        self.all.push(Entry { commit: commit.clone(), owner: None });
        Some(Shown { commit, row, mark })
    }

    fn hide(&mut self, id: &str, owner: usize) {
        self.hidden.entry(id.to_owned()).or_insert(owner);
    }

    /// Lays everything read so far out again with `expanded` as the expanded merges; returns
    /// the shown commits. Reading on continues from there.
    pub fn rebuild(&mut self, expanded: HashSet<String>) -> Vec<Shown> {
        let all = std::mem::take(&mut self.all);
        *self = Self::new(self.visible_lanes, expanded);
        self.all.reserve(all.len());
        all.into_iter().filter_map(|e| self.push_shared(e.commit)).collect()
    }

    /// The collapsed merge hiding commit `id`, if it was read and is hidden.
    pub fn owner_of(&self, id: &str) -> Option<&str> {
        let entry = self.all.iter().find(|e| e.commit.id == id)?;
        entry.owner.map(|o| self.all[o].commit.id.as_str())
    }

    /// Commit `id` was read (shown or hidden).
    pub fn contains(&self, id: &str) -> bool {
        self.all.iter().any(|e| e.commit.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::log::RefLabel;

    fn commit(id: &str, parents: &[&str], branch: Option<&str>) -> Commit {
        Commit {
            id: id.into(),
            parents: parents.iter().map(|p| p.to_string()).collect(),
            author: String::new(),
            author_email: String::new(),
            time: 0,
            subject: String::new(),
            refs: branch.map(|b| vec![RefLabel::Branch(b.into())]).unwrap_or_default(),
        }
    }

    /// main: m merges feature f2-f1 (branch deleted) into b; both from a.
    fn feature_merge() -> Vec<Commit> {
        vec![
            commit("m", &["b", "f2"], Some("main")),
            commit("b", &["a"], None),
            commit("f2", &["f1"], None),
            commit("f1", &["a"], None),
            commit("a", &[], None),
        ]
    }

    fn shown(graph: &mut FoldedGraph, commits: Vec<Commit>) -> Vec<(String, Mark)> {
        commits.into_iter().filter_map(|c| graph.push(c)).map(|s| (s.commit.id.clone(), s.mark)).collect()
    }

    fn ids(list: &[(String, Mark)]) -> Vec<&str> {
        list.iter().map(|(id, _)| id.as_str()).collect()
    }

    #[test]
    fn collapsed_merge_hides_what_it_brought_in() {
        let mut graph = FoldedGraph::new(12, HashSet::new());
        let list = shown(&mut graph, feature_merge());
        assert_eq!(ids(&list), ["m", "b", "a"]);
        assert_eq!(list[0].1, Mark::Collapsed);
        assert_eq!(graph.owner_of("f1"), Some("m"));
        assert_eq!(graph.owner_of("b"), None);
        assert_eq!(graph.len(), 5);
    }

    #[test]
    fn expanded_merge_shows_everything() {
        let mut graph = FoldedGraph::new(12, HashSet::from(["m".to_owned()]));
        let list = shown(&mut graph, feature_merge());
        assert_eq!(ids(&list), ["m", "b", "f2", "f1", "a"]);
        assert_eq!(list[0].1, Mark::Expanded);
    }

    #[test]
    fn rebuild_toggles_without_reading_again() {
        let mut graph = FoldedGraph::new(12, HashSet::new());
        shown(&mut graph, feature_merge());
        let open = graph.rebuild(HashSet::from(["m".to_owned()]));
        assert_eq!(open.len(), 5);
        assert_eq!(open[0].row.segments.iter().filter(|s| s.half == crate::graph::Half::Bottom).count(), 2);
        let closed = graph.rebuild(HashSet::new());
        assert_eq!(closed.len(), 3);
        // Reading on continues from the rebuilt state.
        assert!(graph.push(commit("z", &[], Some("other"))).is_some());
    }

    fn bottoms(shown: &Shown) -> usize {
        shown.row.segments.iter().filter(|s| s.half == crate::graph::Half::Bottom).count()
    }

    #[test]
    fn a_branch_that_still_exists_stays_visible() {
        // The feature branch went on after the merge (f3 on f2) and still exists: its commits are
        // shown, but the collapsed merge leaves out its edge to f2.
        let reordered = vec![
            commit("f3", &["f2"], Some("feature")),
            commit("m", &["b", "f2"], Some("main")),
            commit("f2", &["f1"], None),
            commit("b", &["a"], None),
            commit("f1", &["a"], None),
            commit("a", &[], None),
        ];
        let mut graph = FoldedGraph::new(12, HashSet::new());
        let list: Vec<Shown> = reordered.clone().into_iter().filter_map(|c| graph.push(c)).collect();
        let ids: Vec<_> = list.iter().map(|s| s.commit.id.as_str()).collect();
        assert_eq!(ids, ["f3", "m", "f2", "b", "f1", "a"]);
        assert_eq!(list[1].mark, Mark::Collapsed);
        assert_eq!(bottoms(&list[1]), 2); // m's own first-parent edge and f3's lane passing by
        assert!(list[1].row.segments.iter().all(|s| s.from == s.to)); // no edge bends off to f2
        // Expanding m draws the edge to f2.
        let open = graph.rebuild(HashSet::from(["m".to_owned()]));
        assert_eq!(open[1].mark, Mark::Expanded);
        assert!(open[1].row.segments.iter().any(|s| s.half == crate::graph::Half::Bottom && s.from != s.to));
    }

    #[test]
    fn release_merges_take_no_lane_of_their_own() {
        // main merges develop at every release: d1..d3, merged as m1..m3, all shown through the
        // develop branch. In topological order main's merges come first, one after another.
        let commits = vec![
            commit("m3", &["m2", "d3"], Some("main")),
            commit("m2", &["m1", "d2"], None),
            commit("m1", &["a", "d1"], None),
            commit("d3", &["d2"], Some("develop")),
            commit("d2", &["d1"], None),
            commit("d1", &["a"], None),
            commit("a", &[], None),
        ];
        let mut graph = FoldedGraph::new(12, HashSet::new());
        let list: Vec<Shown> = commits.into_iter().filter_map(|c| graph.push(c)).collect();
        assert_eq!(list.len(), 7);
        assert!(list[..3].iter().all(|s| s.mark == Mark::Collapsed && s.row.node == 0 && s.row.width == 1));
        assert!(list.iter().all(|s| s.row.width <= 2));
    }

    #[test]
    fn nested_merges_are_hidden_with_their_owner() {
        // m merges x, which itself merged y; all hidden behind m.
        let commits = vec![
            commit("m", &["b", "x"], Some("main")),
            commit("b", &["a"], None),
            commit("x", &["x1", "y"], None),
            commit("y", &["a"], None),
            commit("x1", &["a"], None),
            commit("a", &[], None),
        ];
        let mut graph = FoldedGraph::new(12, HashSet::new());
        let list = shown(&mut graph, commits.clone());
        assert_eq!(ids(&list), ["m", "b", "a"]);
        assert_eq!(graph.owner_of("y"), Some("m"));
        // Expanding m shows x collapsed, still hiding y.
        let open = graph.rebuild(HashSet::from(["m".to_owned()]));
        let ids: Vec<_> = open.iter().map(|s| s.commit.id.as_str()).collect();
        assert_eq!(ids, ["m", "b", "x", "x1", "a"]);
        assert_eq!(open[2].mark, Mark::Collapsed);
        assert_eq!(graph.owner_of("y"), Some("x"));
    }

    #[test]
    fn rows_do_not_change_once_read() {
        // A merge's row is final when it is read: batch by batch gives the same rows as a fresh
        // layout of everything.
        let commits = vec![
            commit("m", &["b", "r2"], Some("main")),
            commit("r3", &["r2"], Some("release")),
            commit("b", &["a"], None),
            commit("r2", &["a"], None),
            commit("a", &[], None),
        ];
        let mut graph = FoldedGraph::new(12, HashSet::new());
        let read: Vec<Shown> = commits.into_iter().filter_map(|c| graph.push(c)).collect();
        let fresh = graph.rebuild(HashSet::new());
        let summary = |l: &[Shown]| -> Vec<(String, Mark, GraphRow)> {
            l.iter().map(|s| (s.commit.id.clone(), s.mark, s.row.clone())).collect()
        };
        assert_eq!(summary(&read), summary(&fresh));
        assert_eq!(read[0].mark, Mark::Collapsed);
    }
}

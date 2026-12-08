//! The loaded history and how one commit row looks.

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    App, ClickEvent, Div, InteractiveElement as _, IntoElement, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use himeko_core::fold::{FoldedGraph, Mark, Shown};
use himeko_core::graph::GraphRow;
use himeko_core::log::{Commit, LogStream, RefLabel};
use himeko_core::merge::MergeState;
use himeko_core::repo::Repository;

use crate::graph_paint::{self, lane_color};
use crate::style::{self, MONO};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::tooltip::Tooltip;

pub const ROW_HEIGHT: f32 = 26.;

/// Width of the commit id column; the author and date columns can be resized.
pub const ID_WIDTH: f32 = 88.;

/// Widths of the history's resizable columns, remembered between runs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Columns {
    pub author: f32,
    pub date: f32,
}

impl Columns {
    const SETTING: &str = "columns";
    pub const DEFAULT: Self = Self { author: 150., date: 130. };

    pub fn load() -> Self {
        let saved = crate::settings::get(Self::SETTING);
        let parsed = saved.first().and_then(|v| {
            let (author, date) = v.split_once(',')?;
            Some(Self { author: author.trim().parse().ok()?, date: date.trim().parse().ok()? })
        });
        parsed.map(Self::clamped).unwrap_or(Self::DEFAULT)
    }

    pub fn save(&self) {
        crate::settings::set(Self::SETTING, &[format!("{},{}", self.author.round(), self.date.round())]);
    }

    fn clamped(self) -> Self {
        Self { author: self.author.clamp(48., 400.), date: self.date.clamp(64., 300.) }
    }

    /// The widths after dragging `column`'s left edge to `x`, in a row whose right edge is at `right`.
    pub fn dragged(self, column: ColumnDrag, x: f32, right: f32) -> Self {
        match column {
            ColumnDrag::Author => Self { author: right - x - self.date - ID_WIDTH, ..self },
            ColumnDrag::Date => Self { date: right - x - ID_WIDTH, ..self },
        }
        .clamped()
    }
}

/// Which column's left edge is being dragged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColumnDrag {
    Author,
    Date,
}

/// What follows the pointer while a column edge is dragged: nothing.
pub struct NoGhost;

impl gpui_kit::Render for NoGhost {
    fn render(&mut self, _: &mut Window, _: &mut gpui_kit::Context<Self>) -> impl IntoElement {
        div()
    }
}

/// The titles above the history's columns; the author and date titles' left edges drag to
/// resize those columns (the workspace handles the drag, see [`Columns::dragged`]).
pub fn header(columns: Columns, cx: &App) -> Div {
    let theme = cx.theme();
    let (muted, border, hover) = (theme.muted_foreground, theme.border, theme.primary);
    let edge = |id: &'static str, column: ColumnDrag| {
        div()
            .id(id)
            .absolute()
            .left(px(-3.))
            .top_0()
            .bottom_0()
            .w(px(6.))
            .cursor_col_resize()
            .hover(move |s| s.bg(hover.opacity(0.5)))
            .on_drag(column, |_, _, _, cx| gpui_kit::AppContext::new(cx, |_| NoGhost))
    };
    let title = |text: &'static str| div().px_2().truncate().child(text);
    div()
        .flex_none()
        .h(px(24.))
        .w_full()
        .flex()
        .items_center()
        .border_b_1()
        .border_color(border)
        .text_xs()
        .text_color(muted)
        .child(div().flex_1().min_w_0().pl_1().child(title("Description")))
        .child(
            div()
                .w(px(columns.author))
                .flex_none()
                .relative()
                .child(title("Author"))
                .child(edge("resize-author", ColumnDrag::Author)),
        )
        .child(
            div()
                .w(px(columns.date))
                .flex_none()
                .relative()
                .child(title("Date"))
                .child(edge("resize-date", ColumnDrag::Date)),
        )
        .child(div().w(px(ID_WIDTH)).flex_none().child(title("Commit")))
}
/// Commits read at a time: enough to fill a few screens.
pub const BATCH: usize = 2000;

/// Where the next batch of commits comes from: the running `git log` and the folded graph of
/// what was read. Shared with the background task reading the next batch.
pub struct Pager {
    stream: LogStream,
    graph: FoldedGraph,
}

/// Everything shown for an opened repository, loaded off the UI thread. The history itself is
/// read in batches as the list is scrolled (see [`History::read_more`]); collapsed merges hide
/// the commits they brought in (see [`himeko_core::fold`]).
#[derive(Clone)]
pub struct History {
    pub repo: Repository,
    /// The commit HEAD points at; `None` before the first commit.
    pub head: Option<String>,
    pub branch: Option<String>,
    /// The shown commits.
    pub commits: Vec<Arc<Commit>>,
    pub rows: Vec<GraphRow>,
    /// Per shown commit: whether it is a merge that can be folded.
    pub marks: Vec<Mark>,
    pub graph_lanes: usize,
    /// The graph column never grows wider than this many lanes (a setting): when they are all
    /// taken, the lane that has passed by longest is cut, with arrows where it stops and picks up
    /// again (see [`himeko_core::graph::Layouter::new`]).
    pub max_lanes: usize,
    /// Every commit has been read.
    pub complete: bool,
    pager: Arc<Mutex<Pager>>,
    /// A merge stopped on conflicts, if any.
    pub merge: Option<MergeState>,
    /// A rebase stopped part way, if any.
    pub rebase: Option<himeko_core::rebase::RebaseState>,
    /// Where changes to HEAD, refs and the index land (watched for outside changes).
    pub git_dirs: Vec<std::path::PathBuf>,
    /// Branches, remote branches and tags for the sidebar.
    pub refs: himeko_core::refs::Refs,
    /// Staged and unstaged changes.
    pub changes: himeko_core::worktree::WorkingChanges,
}

/// Commits read by [`History::read_more`] or laid out again by [`History::refold`], to be added
/// with [`History::append`].
pub struct Batch {
    commits: Vec<Arc<Commit>>,
    rows: Vec<GraphRow>,
    marks: Vec<Mark>,
    complete: bool,
    /// Keeps only this many shown commits before adding the batch (the rest was laid out again).
    keep: Option<usize>,
}

impl Batch {
    fn new(shown: Vec<Shown>, complete: bool, keep: Option<usize>) -> Self {
        let mut batch = Self { commits: Vec::new(), rows: Vec::new(), marks: Vec::new(), complete, keep };
        for s in shown {
            batch.commits.push(s.commit);
            batch.rows.push(s.row);
            batch.marks.push(s.mark);
        }
        batch
    }
}

/// Everything a history shows besides the commits and the local changes: where HEAD and every ref
/// point, and a merge or rebase in progress. Cheap to read (a few small git commands side by
/// side), so that coming back to the window can tell whether the history needs reading again.
#[derive(Debug, PartialEq)]
pub struct RefsState {
    pub head: Option<String>,
    pub branch: Option<String>,
    pub merge: Option<himeko_core::merge::MergeState>,
    pub rebase: Option<himeko_core::rebase::RebaseState>,
    pub refs: himeko_core::refs::Refs,
}

impl RefsState {
    /// Reads it. Blocking: call it off the UI thread.
    pub fn read(repo: &Repository) -> Result<Self> {
        use himeko_core::git::joined;
        std::thread::scope(|s| {
            let head = s.spawn(|| {
                anyhow::Ok(
                    himeko_core::git::run(Some(&repo.root), ["rev-parse", "--verify", "--quiet", "HEAD"])
                        .ok()
                        .map(|h| h.trim().to_owned()),
                )
            });
            let branch = s.spawn(|| anyhow::Ok(repo.current_branch()));
            let merge = s.spawn(|| himeko_core::merge::state(repo));
            let rebase = s.spawn(|| himeko_core::rebase::state(repo));
            let refs = himeko_core::refs::load(repo);
            Ok(Self {
                head: joined(head)?,
                branch: joined(branch)?,
                merge: joined(merge)?,
                rebase: joined(rebase)?,
                refs: refs?,
            })
        })
    }
}

impl History {
    /// Opens the repository and shows at least `min_commits` commits (at least one batch);
    /// merges in `expanded` start expanded, the others collapsed; the graph is at most
    /// `max_lanes` wide.
    pub fn load(path: &Path, min_commits: usize, expanded: HashSet<String>, max_lanes: usize) -> Result<Self> {
        let max_lanes = max_lanes.max(1);
        let repo = Repository::open(path)?;
        let graph = FoldedGraph::new(max_lanes, expanded);
        // The reads below are independent git processes, run side by side: starting each one is
        // most of its cost (about 120 ms through wsl.exe for a repository inside WSL).
        use himeko_core::git::joined;
        let (pager, first, state, git_dirs, changes) = std::thread::scope(|s| {
            let repo = &repo;
            let state = s.spawn(|| RefsState::read(repo));
            let git_dirs = s.spawn(|| repo.git_dirs());
            let changes = s.spawn(|| himeko_core::worktree::status(repo));
            let log = (|| {
                let pager = Arc::new(Mutex::new(Pager { stream: LogStream::start(repo)?, graph }));
                let first = Self::read_more(&pager, min_commits.max(BATCH))?;
                anyhow::Ok((pager, first))
            })();
            let (pager, first) = log?;
            anyhow::Ok((pager, first, joined(state)?, joined(git_dirs)?, joined(changes)?))
        })?;
        let RefsState { head, branch, merge, rebase, refs } = state;
        let mut history = Self {
            repo,
            head,
            branch,
            commits: Vec::new(),
            rows: Vec::new(),
            marks: Vec::new(),
            graph_lanes: 1,
            max_lanes,
            complete: false,
            pager,
            merge,
            rebase,
            git_dirs,
            refs,
            changes,
        };
        history.append(first);
        Ok(history)
    }

    /// Whether `state` is what this history was read from: nothing but the working tree's files
    /// can have changed since, so a reload would show the same history.
    pub fn shows(&self, state: &RefsState) -> bool {
        self.head == state.head
            && self.branch == state.branch
            && self.merge == state.merge
            && self.rebase == state.rebase
            && self.refs == state.refs
    }

    /// The pager, for reading the next batch off the UI thread.
    pub fn pager(&self) -> Arc<Mutex<Pager>> {
        self.pager.clone()
    }

    /// Reads on until `n` more commits are shown, or to the end. Blocking: call it off the UI
    /// thread.
    pub fn read_more(pager: &Mutex<Pager>, n: usize) -> Result<Batch> {
        let mut pager = pager.lock().map_err(|_| anyhow::anyhow!("The history reader failed"))?;
        let mut shown = Vec::new();
        while shown.len() < n && !pager.stream.is_done() {
            for c in pager.stream.next_batch(n - shown.len())? {
                shown.extend(pager.graph.push(c));
            }
        }
        let complete = pager.stream.is_done();
        Ok(Batch::new(shown, complete, None))
    }

    /// Lays what was read out again with `expanded` as the expanded merges. With `reveal`, also
    /// expands the merges hiding that commit, if it was read; `expanded` is updated. Blocking.
    pub fn refold(pager: &Mutex<Pager>, expanded: &mut HashSet<String>, reveal: Option<&str>) -> Result<Batch> {
        let mut pager = pager.lock().map_err(|_| anyhow::anyhow!("The history reader failed"))?;
        let mut shown = pager.graph.rebuild(expanded.clone());
        if let Some(id) = reveal {
            // Each round shows the merge's own commits; a nested merge may still hide `id`.
            while let Some(owner) = pager.graph.owner_of(id).map(str::to_owned) {
                expanded.insert(owner);
                shown = pager.graph.rebuild(expanded.clone());
            }
        }
        Ok(Batch::new(shown, pager.stream.is_done(), Some(0)))
    }

    /// Commit `id` was read, shown or hidden behind a collapsed merge.
    pub fn was_read(&self, id: &str) -> bool {
        self.pager.lock().is_ok_and(|p| p.graph.contains(id))
    }

    pub fn append(&mut self, batch: Batch) {
        if let Some(keep) = batch.keep {
            self.commits.truncate(keep);
            self.rows.truncate(keep);
            self.marks.truncate(keep);
            if keep == 0 {
                self.graph_lanes = 1;
            }
        }
        let widest = batch.rows.iter().map(|r| r.width).max().unwrap_or(1);
        self.graph_lanes = self.graph_lanes.max(widest).min(self.max_lanes);
        self.commits.extend(batch.commits);
        self.rows.extend(batch.rows);
        self.marks.extend(batch.marks);
        self.complete = batch.complete;
    }
}

/// One row: graph, refs and subject, author, date, short id. The caller adds id, hover and click.
/// `stash`: the shown stash (its name) was made on this commit, which is marked, more lightly
/// than a selection. `toggle` runs on a click on a foldable merge's node.
#[allow(clippy::too_many_arguments)]
pub fn row(
    history: &History,
    ix: usize,
    selected: bool,
    stash: Option<String>,
    columns: Columns,
    toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let commit = &history.commits[ix];
    let graph_row = history.rows[ix].clone();
    let mark = history.marks[ix];
    let background = if selected {
        theme.list_active
    } else if stash.is_some() {
        theme.list_active.opacity(0.45)
    } else if ix % 2 == 1 && crate::prefs::get(cx).striped_rows {
        theme.list_even
    } else if crate::backdrop::active(cx) {
        // The card's veil shows, and the user's background faintly through it.
        gpui_kit::transparent_black()
    } else {
        theme.background
    };
    // The row background as it shows (the striped and selected ones are see-through), so a node's
    // ring and an open circle hide the lines behind them alike on every row.
    let ring = theme.background.blend(background);

    div()
        .h(px(crate::style::row_h(ROW_HEIGHT)))
        .w_full()
        .flex()
        .items_center()
        .bg(background)
        .text_sm()
        .child(
            div()
                .h_full()
                .flex_none()
                .w(graph_paint::cell_width(history.graph_lanes))
                .overflow_hidden()
                .relative()
                .child(graph_paint::graph_cell(graph_row, mark, history.graph_lanes, ring).size_full())
                .when(matches!(mark, Mark::Collapsed | Mark::Expanded), |cell| {
                    let x = graph_paint::node_x(&history.rows[ix], history.graph_lanes);
                    cell.child(
                        div()
                            .id("fold")
                            .absolute()
                            .top_0()
                            .left(px(x - 8.))
                            .w(px(16.))
                            .h_full()
                            .cursor_pointer()
                            .on_click(move |e, window, cx| {
                                cx.stop_propagation();
                                toggle(e, window, cx);
                            }),
                    )
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap_1()
                .overflow_hidden()
                .children(stash.map(|name| stash_badge(name, cx)))
                .children({
                    let prefs = crate::prefs::get(cx);
                    let shown =
                        badges(&commit.refs, prefs.show_tags, prefs.show_local_labels, prefs.show_remote_labels);
                    let lane = history.rows[ix].node_color;
                    let first = shown.first().map(|b| ref_badge(&b.label, b.synced, lane, cx).into_any_element());
                    let more = (shown.len() > 1).then(|| more_badge(ix, &shown[1..], cx).into_any_element());
                    first.into_iter().chain(more)
                })
                .child(div().truncate().child(commit.subject.clone())),
        )
        .child(
            div()
                .w(px(columns.author))
                .flex_none()
                .px_2()
                .flex()
                .items_center()
                .gap_2()
                .text_color(theme.muted_foreground)
                .child(style::author_avatar(&commit.author, &commit.author_email, history.refs.on_github(), 18., cx))
                .child(div().min_w_0().truncate().child(commit.author.clone())),
        )
        .child({
            let exact = style::format_time(commit.time);
            div()
                .id(("date", ix))
                .w(px(columns.date))
                .flex_none()
                .px_2()
                .truncate()
                .text_color(theme.muted_foreground)
                .child(style::format_list_time(commit.time))
                .tooltip(move |window, cx| Tooltip::new(exact.clone()).build(window, cx))
        })
        .child(
            div()
                .w(px(ID_WIDTH))
                .flex_none()
                .px_2()
                .whitespace_nowrap()
                .overflow_hidden()
                .font_family(MONO)
                .text_color(theme.muted_foreground)
                .child(commit.short_id().to_owned()),
        )
}

/// A ref as its commit's row shows it.
struct Badge {
    label: RefLabel,
    /// A local branch whose remote branch (`origin/main` for `main`) is on the same commit: one
    /// badge for both, marked with a cloud.
    synced: bool,
}

/// The badges of a commit's refs, the most telling first: the checked-out branch, other
/// branches, tags (unless `tags` is off), then remote branches; a remote branch with its local
/// twin here is left out.
/// The badges of a row's refs: a remote branch at the same commit as its local one is folded
/// into it (shown as synced); tags, local and remote branches can each be turned off, except the
/// checked-out branch.
fn badges(refs: &[RefLabel], tags: bool, locals: bool, remotes: bool) -> Vec<Badge> {
    let branch_of_remote = |remote: &str| remote.split_once('/').map(|(_, branch)| branch.to_owned());
    let remote_branches: Vec<String> =
        refs.iter().filter_map(|r| if let RefLabel::Remote(n) = r { branch_of_remote(n) } else { None }).collect();
    let local: Vec<&str> = refs
        .iter()
        .filter_map(|r| match r {
            RefLabel::Head(n) => Some(n.as_str()),
            RefLabel::Branch(n) if locals => Some(n.as_str()),
            _ => None,
        })
        .collect();
    let mut out: Vec<Badge> = refs
        .iter()
        .filter(|r| match r {
            RefLabel::Tag(_) => tags,
            RefLabel::Branch(_) => locals,
            RefLabel::Remote(_) => remotes,
            RefLabel::Head(_) | RefLabel::DetachedHead => true,
        })
        .filter(
            |r| !matches!(r, RefLabel::Remote(n) if branch_of_remote(n).is_some_and(|b| local.contains(&b.as_str()))),
        )
        .map(|r| Badge {
            synced: matches!(r, RefLabel::Head(n) | RefLabel::Branch(n) if remote_branches.contains(n)),
            label: r.clone(),
        })
        .collect();
    out.sort_by_key(|b| match b.label {
        RefLabel::Head(_) | RefLabel::DetachedHead => 0,
        RefLabel::Branch(_) => 1,
        RefLabel::Tag(_) => 2,
        RefLabel::Remote(_) => 3,
    });
    out
}

/// The shown stash on the commit it was made on: outlined, with the stash icon.
fn stash_badge(name: String, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    div()
        .flex_none()
        .h(px(18.))
        .px_1p5()
        .rounded(px(4.))
        .flex()
        .items_center()
        .gap_1()
        .text_xs()
        .border_1()
        .border_color(theme.muted_foreground)
        .text_color(theme.foreground)
        .child(Icon::new(IconName::Archive).size(px(11.)))
        .child(name)
}

/// "+N" for the badges past the first, their names in a tooltip.
fn more_badge(ix: usize, rest: &[Badge], cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let names = rest
        .iter()
        .map(|b| match &b.label {
            RefLabel::Head(n) | RefLabel::Branch(n) | RefLabel::Remote(n) => n.clone(),
            RefLabel::Tag(n) => format!("tag {n}"),
            RefLabel::DetachedHead => "HEAD".to_owned(),
        })
        .collect::<Vec<_>>()
        .join("\n");
    div()
        .id(("more-refs", ix))
        .flex_none()
        .h(px(18.))
        .px_1p5()
        .rounded(px(4.))
        .flex()
        .items_center()
        .text_xs()
        .border_1()
        .border_color(theme.border)
        .text_color(theme.muted_foreground)
        .child(format!("+{}", rest.len()))
        .tooltip(move |window, cx| Tooltip::new(names.clone()).build(window, cx))
}

/// A ref on its commit's row, styled by kind: the checked-out branch filled with its lane's
/// color, other local branches tinted with it, remote branches outlined, tags amber. `synced`
/// adds a cloud: the remote branch of that name is here too.
fn ref_badge(label: &RefLabel, synced: bool, lane: usize, cx: &App) -> gpui_kit::Div {
    let theme = cx.theme();
    let dark = style::is_dark(cx);
    let lane = lane_color(lane, dark);
    let amber = style::modified_fg(cx);
    let base = div().flex_none().h(px(18.)).px_1p5().rounded(px(4.)).flex().items_center().gap_1().text_xs();
    let icon = |name: IconName| Icon::new(name).size(px(11.));
    match label {
        RefLabel::Head(name) => base
            .bg(lane)
            .text_color(gpui_kit::white())
            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
            .child(icon(IconName::Check))
            .child(name.clone())
            .when(synced, |d| d.child(icon(IconName::Cloud))),
        RefLabel::DetachedHead => {
            base.bg(lane).text_color(gpui_kit::white()).font_weight(gpui_kit::FontWeight::SEMIBOLD).child("HEAD")
        }
        RefLabel::Branch(name) => base
            .bg(lane.opacity(0.18))
            .text_color(lane)
            .child(name.clone())
            .when(synced, |d| d.child(icon(IconName::Cloud))),
        RefLabel::Remote(name) => base
            .border_1()
            .border_color(theme.border)
            .text_color(theme.muted_foreground)
            .child(icon(IconName::Cloud))
            .child(name.clone()),
        RefLabel::Tag(name) => {
            base.bg(amber.opacity(0.16)).text_color(amber).child(icon(IconName::Tag)).child(name.clone())
        }
    }
}

#[cfg(test)]
mod column_tests {
    use super::*;

    #[test]
    fn dragging_an_edge_resizes_its_column_within_limits() {
        let c = Columns { author: 150., date: 130. };
        // Row from 0 to 1000: the date column starts at 1000 - 88 - 130 = 782.
        assert_eq!(c.dragged(ColumnDrag::Date, 732., 1000.), Columns { author: 150., date: 180. });
        assert_eq!(c.dragged(ColumnDrag::Author, 582., 1000.), Columns { author: 200., date: 130. });
        assert_eq!(c.dragged(ColumnDrag::Author, 990., 1000.).author, 48.);
        assert_eq!(c.dragged(ColumnDrag::Date, 0., 1000.).date, 300.);
    }
}

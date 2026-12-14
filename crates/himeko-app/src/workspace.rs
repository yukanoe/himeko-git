//! The main window. Dialogs and popups stay inside it as overlays (gpui-kit's `Root`), never as
//! separate OS windows.

use std::cell::Cell;
use std::collections::HashSet;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::DragMoveEvent;
use gpui_kit::assets::IconName;
use gpui_kit::component::TitleBar;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::Input;
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _};
use gpui_kit::component::{h_resizable, resizable_panel, v_resizable};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, App, AppContext as _, Bounds, Context, Entity, Focusable as _, InteractiveElement as _,
    IntoElement, ParentElement as _, PathPromptOptions, Render, ScrollStrategy, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, TitlebarOptions, UniformListScrollHandle,
    WeakEntity, Window, WindowBounds, WindowOptions, div, px, size, uniform_list,
};
use himeko_core::binary;
use himeko_core::details::{self, CommitDetails};
use himeko_core::diff::{self, DiffLine, FileDiff};
use himeko_core::file_tree::{self, TreeRow};
use himeko_core::git::{self as core_git, Cancel};
use himeko_core::log::{Commit, RefLabel};
use himeko_core::merge::{self, MergeOutcome, Side};
use himeko_core::ops::{self, CheckoutTarget, ResetMode};
use himeko_core::remote;
use himeko_core::repo::Repository;
use himeko_core::stash::{self, Stash};

use crate::commit_list::{self, History};
use crate::diff_view::{self as shown, ShownDiff};
use crate::repo_list::{self, RepoList};
use crate::repo_watch::{RepoWatcher, WorktreeWatcher};
use crate::{details_pane, merge_banner, sidebar};

mod branch_compare;
mod changes;
mod clone_dialog;
mod diff_find;
mod gone_branches;
pub(crate) mod keys;
mod prompts;
mod rebasing;
pub(crate) use rebasing::rebase_allowed;
mod ref_actions;
mod refresh;
mod remote_dialog;
mod repo_tabs;
mod search;
mod worktrees;

pub fn open_main_window(initial: Option<PathBuf>, cx: &mut App) {
    // Our own title bar holds the toolbar; the title still names the window in the taskbar.
    let options = WindowOptions {
        titlebar: Some(TitlebarOptions { title: Some("HimekoGit".into()), ..TitleBar::title_bar_options() }),
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1280.), px(860.)), cx))),
        window_background: crate::chrome::background(cx),
        app_id: Some(crate::chrome::APP_ID.into()),
        icon: crate::chrome::window_icon(),
        ..TitleBar::window_options()
    };
    let opened = gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| {
            let mut workspace = Workspace::new(window, cx);
            workspace.check_repo_folders(cx);
            workspace.answer_git_questions(window, cx);
            if let Some(path) = initial {
                workspace.open(path, cx);
            }
            // Shortcuts work from the start, before anything is clicked.
            workspace.focus.focus(window, cx);
            workspace
        })
    });
    cx.spawn(async move |_| {
        opened.await.expect("failed to open the main window");
    })
    .detach();
}

/// What the main area shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// The commit history with the selected commit's details.
    History,
    /// Staged and unstaged changes, and the commit box.
    Changes,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DetailTab {
    Commit,
    Changes,
}

enum State {
    /// Nothing opened yet; shows the git version found (or why none was).
    Empty {
        git_status: SharedString,
    },
    Loading(PathBuf),
    Failed(SharedString),
    Loaded(Rc<History>),
}

/// Something loaded off the UI thread for the current selection.
enum Pending<T> {
    None,
    Loading,
    Loaded(Rc<T>),
    Failed(SharedString),
}

pub struct Workspace {
    state: State,
    selected: Option<usize>,
    /// The commit whose details are shown: the previous one until the selected one's details and
    /// first diff have loaded, so the summary line, files and diff change together.
    shown_commit: Option<std::sync::Arc<Commit>>,
    details: Pending<CommitDetails>,
    /// The stash shown below the history instead of a commit (picked in the sidebar); no commit
    /// is selected then.
    stash: Option<Stash>,
    /// Two branches compared, shown instead of a commit; no commit is selected then.
    compare: Option<branch_compare::Comparing>,
    /// The selected commit's files and diffs get the whole window: the history, the sidebar and
    /// the repository list are folded away (Cmd/Ctrl+Shift+E, Esc to go back).
    wide: bool,
    /// The shown stash's base commit while the history is brought to it: shown, not selected.
    revealing: Option<String>,
    selected_file: Option<usize>,
    /// The selected commit's files as tree rows.
    file_rows: Rc<Vec<TreeRow>>,
    /// Folded folders of the file tree (paths ending in `/`); kept from commit to commit.
    folded_dirs: HashSet<String>,
    diff: Pending<ShownDiff>,
    commit_scroll: UniformListScrollHandle,
    diff_scroll: UniformListScrollHandle,
    files_scroll: UniformListScrollHandle,
    unstaged_scroll: UniformListScrollHandle,
    staged_scroll: UniformListScrollHandle,
    /// Below the history: the selected commit's message, or its files and diff.
    detail_tab: DetailTab,
    // Dropping a task cancels it: a newer selection replaces the older load.
    _load: Option<Task<()>>,
    /// The next batch of commits being read.
    _more: Option<Task<()>>,
    _details_load: Option<Task<()>>,
    _diff_load: Option<Task<()>>,
    _appearance_changes: Subscription,
    /// Lays the history out again when the widest graph allowed changes.
    _prefs_changes: Subscription,
    /// Reloads when the repository changes on disk.
    watcher: Option<RepoWatcher>,
    /// Refreshes the local changes when files of the working tree change.
    worktree_watcher: Option<WorktreeWatcher>,
    _status_load: Option<Task<()>>,
    /// Coming back to the window: reads whether HEAD or the refs moved (see `refresh_on_focus`).
    _focus_check: Option<Task<()>>,
    /// Looking for listed repositories whose folder is gone (see `check_repo_folders`).
    _folder_check: Option<Task<()>>,
    /// When the last fetch (automatic or not) of the current repository started.
    last_fetch: Option<Instant>,
    _auto_fetch: Task<()>,
    _activation: Subscription,
    /// Operations of the app in flight; their own writes are not outside changes.
    ops_running: usize,
    /// Outside changes reported before this instant are ignored (see `repo_changed`).
    quiet_until: Option<Instant>,
    /// A column drag changed the widths since they were last saved.
    columns_dirty: bool,
    /// Repositories opened before, listed left of the sidebar.
    repo_list: RepoList,
    view: View,
    /// The Local Changes view's selected file and its diff.
    change_sel: Option<changes::ChangeSel>,
    change_diff: Pending<ShownDiff>,
    change_diff_scroll: UniformListScrollHandle,
    _change_diff_load: Option<Task<()>>,
    commit_message: Entity<TextareaState>,
    _commit_message_changes: Subscription,
    /// The fetch, pull or push running, if any (one at a time).
    net: Option<NetOp>,
    /// A clone running, by its cancel.
    cloning: Option<himeko_core::git::Cancel>,
    /// The load in flight was started by opening a repository (not a reload): list it once loaded.
    remember_repo: bool,
    /// A repository being opened while the previous one stays on screen; shown in its place once
    /// loaded, so the window changes once instead of going blank.
    opening: Option<PathBuf>,
    /// Repositories shown before, most recent first, kept as they were left: coming back to one
    /// shows it at once (then reloads it quietly).
    kept: Vec<(PathBuf, RepoView)>,
    /// The choices the shown diffs were colored with; when they change, the diffs are read again.
    diff_colors: DiffColors,
    /// Folded sidebar sections (see `sidebar` for the keys).
    collapsed: HashSet<String>,
    /// Remotes and branch folders the sidebar has shown already (by collapsed-set key). One seen
    /// for the first time starts folded; after that it stays as the user left it.
    seen_folds: HashSet<String>,
    /// Merges the user expanded in the history (by id); every other merge is collapsed.
    expanded: HashSet<String>,
    /// Laying the history out again after a merge was folded or unfolded.
    _refold: Option<Task<()>>,
    /// The sidebar's filter box, and its text as of the last change.
    ref_filter: Entity<InputState>,
    ref_filter_text: String,
    _ref_filter_changes: Subscription,
    /// The search box above the history, and its matches.
    search_input: Entity<InputState>,
    _search_events: Subscription,
    search: search::Search,
    _search: Option<Task<()>>,
    /// A file to select in the next commit whose details load (from a file's history).
    pending_file: Option<String>,
    /// The window's own focus, under which the keyboard shortcuts apply.
    focus: gpui_kit::FocusHandle,
    /// What Cmd/Ctrl+C copies: the last thing clicked.
    copy_target: CopyTarget,
    /// The diff line number clicked last (file, side, number): a Shift-click copies the lines
    /// from it to the one clicked.
    line_anchor: Option<(String, details_pane::LineSide, u32)>,
    /// A commit's diffs leave out changes that are whitespace only (`git diff -w`).
    ignore_whitespace: bool,
    /// A commit's diffs show the whole file, not three lines around each change; and the same
    /// for two branches compared, where it starts on (a review reads the code around changes).
    whole_file_commits: bool,
    whole_file_compare: bool,
    /// The find box above the diffs.
    diff_find: diff_find::DiffFind,
}

/// What was clicked last, for Cmd/Ctrl+C (see `keys`).
pub(crate) enum CopyTarget {
    /// The selected commit's full id, or the shown stash's name.
    Selection,
    /// A branch, remote branch, tag or stash in the sidebar, by name; a changed file, by its path
    /// in the repository (as its menu's Copy relative path).
    Name(String),
    /// A repository in the list, by path.
    Path(PathBuf),
}

/// How long after an operation of the app the watcher's reports are taken as its own writes.
const OP_QUIET: Duration = Duration::from_millis(1000);
/// The same after a load.
const LOAD_QUIET: Duration = Duration::from_millis(300);
/// Repositories kept as they were left (see `Workspace::kept`).
const KEPT_REPOS: usize = 5;

/// What a diff's colors depend on besides the file: syntax colors on, full TypeScript, colors
/// from the whole file, and dark.
type DiffColors = (bool, bool, bool, bool);

fn diff_colors(cx: &App) -> DiffColors {
    let p = crate::prefs::get(cx);
    (p.syntax_colors, p.full_typescript, p.whole_file_colors, crate::style::is_dark(cx))
}

/// A repository's view put aside while another is shown.
struct RepoView {
    history: Rc<History>,
    selected: Option<usize>,
    shown_commit: Option<std::sync::Arc<Commit>>,
    details: Pending<CommitDetails>,
    selected_file: Option<usize>,
    file_rows: Rc<Vec<TreeRow>>,
    folded_dirs: HashSet<String>,
    diff: Pending<ShownDiff>,
    commit_scroll: UniformListScrollHandle,
    diff_scroll: UniformListScrollHandle,
    files_scroll: UniformListScrollHandle,
    detail_tab: DetailTab,
    view: View,
    change_sel: Option<changes::ChangeSel>,
    collapsed: HashSet<String>,
    seen_folds: HashSet<String>,
    expanded: HashSet<String>,
    last_fetch: Option<Instant>,
    /// As [`Workspace::diff_colors`] when it was put aside.
    diff_colors: DiffColors,
}
/// The next batch is read once the list shows a row this close to the end of what was read.
const PREFETCH: usize = 300;

impl Workspace {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Follow the OS switching between light and dark while set to System.
        let appearance_changes = cx.observe_window_appearance(window, |this, _, cx| {
            crate::prefs::system_appearance_changed(cx);
            this.recolor_diffs(cx);
        });
        // Coming back to the window (after working in another git client) shows the current state.
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.check_repo_folders(cx);
                if this.ops_running == 0 {
                    this.refresh_on_focus(cx);
                }
            }
        });
        let prefs_changes = cx.observe_global::<crate::prefs::Prefs>(|this, cx| {
            let lanes = crate::prefs::get(cx).graph_lanes as usize;
            if this.history().is_some_and(|h| h.max_lanes != lanes) {
                this.reload(cx);
            }
            this.recolor_diffs(cx);
        });
        let ref_filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter branches and tags").clean_on_escape());
        let ref_filter_changes = cx.subscribe_in(&ref_filter, window, |this, input, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.ref_filter_text = input.read(cx).value().to_string();
                cx.notify();
            }
        });
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search commits: message, author or id").clean_on_escape()
        });
        let search_events =
            cx.subscribe_in(&search_input, window, |this, input, event: &InputEvent, _, cx| match event {
                InputEvent::Change => {
                    let query = input.read(cx).value().to_string();
                    if query != this.search.query {
                        this.search_changed(query, cx);
                    }
                }
                InputEvent::PressEnter { shift, .. } => this.search_step(if *shift { -1 } else { 1 }, cx),
                _ => {}
            });
        let commit_message =
            cx.new(|cx| TextareaState::new(window, cx).placeholder("Commit message (first line: a short summary)"));
        // The Commit button is enabled once there is a message.
        // Typing enables the Commit button; Ctrl+Enter (Cmd+Enter) commits.
        let commit_message_changes =
            cx.subscribe_in(&commit_message, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { secondary: true, .. } = event {
                    this.commit_staged(window, cx);
                }
                cx.notify();
            });
        let diff_find = diff_find::DiffFind::new(window, cx);
        Self {
            ignore_whitespace: false,
            whole_file_commits: false,
            whole_file_compare: true,
            diff_find,
            view: View::History,
            change_sel: None,
            change_diff: Pending::None,
            change_diff_scroll: UniformListScrollHandle::new(),
            _change_diff_load: None,
            commit_message,
            _commit_message_changes: commit_message_changes,
            search_input,
            _search_events: search_events,
            search: search::Search::default(),
            _search: None,
            pending_file: None,
            focus: cx.focus_handle(),
            copy_target: CopyTarget::Selection,
            line_anchor: None,
            ref_filter,
            ref_filter_text: String::new(),
            _ref_filter_changes: ref_filter_changes,
            _appearance_changes: appearance_changes,
            _prefs_changes: prefs_changes,
            watcher: None,
            worktree_watcher: None,
            _status_load: None,
            _focus_check: None,
            _folder_check: None,
            last_fetch: None,
            _auto_fetch: refresh::auto_fetch_loop(window, cx),
            _activation: activation,
            ops_running: 0,
            quiet_until: None,
            collapsed: sidebar::default_collapsed(),
            seen_folds: HashSet::new(),
            expanded: HashSet::new(),
            _refold: None,
            state: State::Empty { git_status: git_status().into() },
            selected: None,
            shown_commit: None,
            details: Pending::None,
            stash: None,
            compare: None,
            wide: false,
            revealing: None,
            selected_file: None,
            file_rows: Rc::default(),
            folded_dirs: HashSet::new(),
            columns_dirty: false,
            repo_list: RepoList::load(),
            remember_repo: false,
            opening: None,
            kept: Vec::new(),
            diff_colors: diff_colors(cx),
            net: None,
            cloning: None,
            diff: Pending::None,
            commit_scroll: UniformListScrollHandle::new(),
            diff_scroll: UniformListScrollHandle::new(),
            files_scroll: UniformListScrollHandle::new(),
            unstaged_scroll: UniformListScrollHandle::new(),
            staged_scroll: UniformListScrollHandle::new(),
            detail_tab: DetailTab::Changes,
            _load: None,
            _more: None,
            _details_load: None,
            _diff_load: None,
        }
    }

    /// Looks, off the UI thread, for listed repositories whose folder is gone, to show them dimmed:
    /// at the start and whenever the window is focused again (one may have been deleted meanwhile).
    fn check_repo_folders(&mut self, cx: &mut Context<Self>) {
        let folders = self.repo_list.folders();
        self._folder_check = Some(cx.spawn(async move |this, cx| {
            let missing = cx.background_executor().spawn(async move { repo_list::folders_missing(folders) }).await;
            this.update(cx, |this, cx| {
                if this.repo_list.missing != missing {
                    this.repo_list.missing = missing;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// Folds the sidebar's remotes and branch folders not shown before: there can be many
    /// branches, so the user opens one level at a time. The folders holding the current branch
    /// start open, so it shows without digging.
    fn fold_new_groups(&mut self) {
        let Some(history) = self.history().cloned() else { return };
        let refs = &history.refs;
        let head: HashSet<String> = (refs.branches.iter().filter(|b| b.is_head))
            .flat_map(|b| sidebar::folder_keys(sidebar::BRANCHES, &b.name))
            .collect();
        for key in group_keys(refs) {
            if self.seen_folds.insert(key.clone()) && !head.contains(&key) {
                self.collapsed.insert(key);
            }
        }
    }

    /// Folds every remote and branch folder in the sidebar except the way to the current branch
    /// (the default branch shows anyway, above the folders).
    pub(crate) fn fold_to_current(&mut self, cx: &mut Context<Self>) {
        let Some(history) = self.history().cloned() else { return };
        let refs = &history.refs;
        let open = way_to_current(refs);
        for key in group_keys(refs) {
            self.seen_folds.insert(key.clone());
            if open.contains(&key) {
                self.collapsed.remove(&key);
            } else {
                self.collapsed.insert(key);
            }
        }
        self.collapsed.remove(sidebar::BRANCHES);
        self.collapsed.remove(sidebar::REMOTES);
        cx.notify();
    }

    pub(crate) fn history(&self) -> Option<&Rc<History>> {
        match &self.state {
            State::Loaded(h) => Some(h),
            _ => None,
        }
    }

    /// Opens the repository at `path` (a submodule or another worktree from the sidebar), replacing
    /// whatever was shown.
    pub(crate) fn open_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.open(path, cx);
    }

    fn open(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.remember_repo = true;
        self.opening = None;
        if self.history().is_some_and(|h| repo_list::same_path(&h.repo.root, &path)) {
            // The one shown (perhaps while another was being opened, which stops): read it again.
            self._load = None;
            self.reload(cx);
            cx.notify();
            return;
        }
        if let Some(ix) = self.kept.iter().position(|(p, _)| repo_list::same_path(p, &path)) {
            // Shown before: as it was left, at once; then read again in case it changed.
            let (_, view) = self.kept.remove(ix);
            self.keep_current();
            self.restore(view, cx);
            self.reload(cx);
            let query = self.search.query.clone();
            self.search_changed(query, cx);
        } else if matches!(self.state, State::Loaded(_)) {
            // The shown repository stays until this one is read (see `load`).
            self.opening = Some(path.clone());
            self.load(path, None, 0, true, cx);
        } else {
            self.state = State::Loading(path.clone());
            self.reset_repo_view();
            self.load(path, None, 0, true, cx);
        }
        cx.notify();
    }

    /// Puts the shown repository's view aside, to come back to it as it was.
    fn keep_current(&mut self) {
        if !matches!(self.state, State::Loaded(_)) {
            return;
        }
        let State::Loaded(history) = std::mem::replace(&mut self.state, State::Failed(SharedString::default())) else {
            return;
        };
        // What was being read for it is dropped; its details and diff are read again on return.
        self._more = None;
        self._refold = None;
        self._status_load = None;
        self._change_diff_load = None;
        // A shown stash is not kept: the repository comes back with nothing selected.
        let complete = self.stash.is_none()
            && matches!(self.details, Pending::Loaded(_))
            && matches!(self.diff, Pending::Loaded(_) | Pending::None);
        let view = RepoView {
            selected: self.selected,
            shown_commit: self.shown_commit.take(),
            details: if complete { std::mem::replace(&mut self.details, Pending::None) } else { Pending::None },
            selected_file: self.selected_file,
            file_rows: std::mem::take(&mut self.file_rows),
            folded_dirs: std::mem::take(&mut self.folded_dirs),
            diff: if complete { std::mem::replace(&mut self.diff, Pending::None) } else { Pending::None },
            commit_scroll: std::mem::replace(&mut self.commit_scroll, UniformListScrollHandle::new()),
            diff_scroll: std::mem::replace(&mut self.diff_scroll, UniformListScrollHandle::new()),
            files_scroll: std::mem::replace(&mut self.files_scroll, UniformListScrollHandle::new()),
            detail_tab: self.detail_tab,
            view: self.view,
            change_sel: self.change_sel.take(),
            collapsed: std::mem::take(&mut self.collapsed),
            seen_folds: std::mem::take(&mut self.seen_folds),
            expanded: std::mem::take(&mut self.expanded),
            last_fetch: self.last_fetch.take(),
            diff_colors: self.diff_colors,
            history,
        };
        let root = view.history.repo.root.clone();
        self.kept.retain(|(p, _)| !repo_list::same_path(p, &root));
        self.kept.insert(0, (root, view));
        // Pinned repositories are always kept, so their tabs switch at once; of the others, the
        // most recently left.
        let mut others = 0;
        let pinned = &self.repo_list;
        self.kept.retain(|(p, _)| {
            pinned.is_pinned(p) || {
                others += 1;
                others <= KEPT_REPOS
            }
        });
        self.clear_selection();
    }

    /// Shows a repository put aside by [`Self::keep_current`].
    fn restore(&mut self, v: RepoView, cx: &mut Context<Self>) {
        self.state = State::Loaded(v.history);
        self.shown_commit = v.shown_commit;
        self.details = v.details;
        self.selected_file = v.selected_file;
        self.file_rows = v.file_rows;
        self.folded_dirs = v.folded_dirs;
        self.diff = v.diff;
        self.commit_scroll = v.commit_scroll;
        self.diff_scroll = v.diff_scroll;
        self.files_scroll = v.files_scroll;
        self.detail_tab = v.detail_tab;
        self.view = v.view;
        self.change_sel = v.change_sel;
        self.change_diff = Pending::None;
        self.collapsed = v.collapsed;
        self.seen_folds = v.seen_folds;
        self.expanded = v.expanded;
        self.last_fetch = v.last_fetch;
        self.selected = v.selected;
        // Its details were still being read when it was left: read them again.
        if let Some(ix) = v.selected.filter(|_| !matches!(self.details, Pending::Loaded(_))) {
            self.clear_selection();
            self.select_commit(ix, cx);
        } else if v.diff_colors != self.diff_colors
            && let Some(ix) = self.selected_file
        {
            // Its diff was colored with other choices (or the other theme): color it again.
            self.select_file(ix, cx);
        }
        self.ensure_watcher(cx);
        if self.view == View::Changes {
            self.reselect_change(cx);
        }
    }

    /// Reads the shown diffs again when the choices they were colored with changed: a setting
    /// for syntax colors, or light and dark.
    fn recolor_diffs(&mut self, cx: &mut Context<Self>) {
        let now = diff_colors(cx);
        if now == self.diff_colors {
            return;
        }
        self.diff_colors = now;
        if let (Some(ix), Pending::Loaded(_)) = (self.selected_file, &self.details) {
            self.select_file(ix, cx);
        }
        if let Some(sel) = self.change_sel.clone() {
            self.select_change(sel, true, cx);
        }
    }

    /// A repository shown for the first time: its view starts afresh.
    fn reset_repo_view(&mut self) {
        self.last_fetch = None;
        self.view = View::History;
        self.change_sel = None;
        self.change_diff = Pending::None;
        self.collapsed = sidebar::default_collapsed();
        self.seen_folds.clear();
        self.expanded.clear();
        self.folded_dirs.clear();
        self.commit_scroll = UniformListScrollHandle::new();
        self.diff_scroll = UniformListScrollHandle::new();
        self.files_scroll = UniformListScrollHandle::new();
        self.clear_selection();
    }

    /// Loads the current repository again after an operation, keeping the selected commit when it
    /// still exists. The old history stays on screen until the new one is there. As many commits
    /// as were read before are read again, so the list keeps its depth.
    fn reload(&mut self, cx: &mut Context<Self>) {
        // Another repository is being opened and will replace this one: reloading would cancel
        // that load and leave it opening forever.
        if self.opening.is_some() {
            return;
        }
        let Some(history) = self.history() else { return };
        let path = history.repo.root.clone();
        let reselect = self.selected.map(|ix| history.commits[ix].id.clone());
        let depth = history.commits.len();
        self.load(path, reselect, depth, false, cx);
    }

    /// Loads `path`'s history on a background thread, reading at least `min_commits` commits; the
    /// previous load, if any, is dropped. `fresh`: `path` is being opened, so the shown repository
    /// (if another) is put aside when it is read, and its view starts afresh.
    /// Then selects `reselect` (a commit id) if present, else the first commit. When the reselected
    /// commit is the one already shown, its details and diff stay as they are (no flicker on a
    /// reload that changed nothing).
    fn load(
        &mut self,
        path: PathBuf,
        reselect: Option<String>,
        min_commits: usize,
        fresh: bool,
        cx: &mut Context<Self>,
    ) {
        self._more = None; // reads from the old history's stream
        self._refold = None;
        let expanded = self.expanded.clone();
        let max_lanes = crate::prefs::get(cx).graph_lanes as usize;
        self._load = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { History::load(&path, min_commits, expanded, max_lanes) })
                .await;
            this.update(cx, |this, cx| {
                if fresh {
                    this.opening = None;
                    this.keep_current();
                    this.reset_repo_view();
                }
                this.state = match result {
                    Ok(history) => {
                        if std::mem::take(&mut this.remember_repo) {
                            this.repo_list.add(&history.repo.root);
                        }
                        State::Loaded(Rc::new(history))
                    }
                    Err(e) => State::Failed(format!("{e:#}").into()),
                };
                // Changes made by this load's own git calls (there should be none) are not news.
                this.quiet_until = Some(Instant::now() + LOAD_QUIET);
                this.ensure_watcher(cx);
                this.fold_new_groups();
                if this.history().is_some_and(|h| h.commits.is_empty()) {
                    this.view = View::Changes; // nothing else to show before the first commit
                }
                if this.view == View::Changes {
                    this.reselect_change(cx);
                }
                let Some(history) = this.history().cloned().filter(|h| !h.commits.is_empty()) else {
                    this.clear_selection();
                    cx.notify();
                    return;
                };
                if !this.reread_compare(cx)
                    && !this.keep_stash(&history)
                    && !reselect.as_ref().is_some_and(|id| this.reselect(&history, id, cx))
                {
                    {
                        this.clear_selection();
                        this.select_commit(0, cx);
                        this.commit_scroll.scroll_to_item(0, ScrollStrategy::Top);
                    }
                }
                if fresh {
                    // The query stays: look for it in the newly opened repository.
                    let query = this.search.query.clone();
                    this.search_changed(query, cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Watches the loaded repository's git dirs, unless they are watched already.
    fn ensure_watcher(&mut self, cx: &mut Context<Self>) {
        let Some(history) = self.history() else {
            self.watcher = None;
            self.worktree_watcher = None;
            return;
        };
        // Windows gets no change notices from a WSL distribution's file server (watching fails
        // with "Incorrect function"): such a repository is read again when the window is focused.
        if himeko_core::wsl::WslPath::parse(&history.repo.root).is_some() {
            self.watcher = None;
            self.worktree_watcher = None;
            return;
        }
        if !self.worktree_watcher.as_ref().is_some_and(|w| w.root == history.repo.root) {
            let (root, dirs) = (history.repo.root.clone(), history.git_dirs.clone());
            self.worktree_watcher = WorktreeWatcher::start(root, dirs, cx)
                .map_err(|e| eprintln!("Cannot watch the working tree: {e:#}"))
                .ok();
        }
        let Some(history) = self.history() else { return };
        if self.watcher.as_ref().is_some_and(|w| w.dirs == history.git_dirs) {
            return;
        }
        self.watcher = match RepoWatcher::start(history.git_dirs.clone(), cx) {
            Ok(w) => Some(w),
            Err(e) => {
                // The app still works; it only misses outside changes until it is focused again.
                eprintln!("Cannot watch the repository: {e:#}");
                None
            }
        };
    }

    /// Something outside the app changed the repository (another git client, a terminal).
    /// Ignored while an operation of the app runs and shortly after it, since those are its own.
    pub(crate) fn repo_changed(&mut self, cx: &mut Context<Self>) {
        if self.ops_running > 0 || self.quiet_until.is_some_and(|t| Instant::now() < t) {
            return;
        }
        self.reload(cx);
    }

    /// Runs a repository-changing operation off the UI thread, reports its outcome as a
    /// notification, then reloads the history.
    fn run_op(
        &mut self,
        op: impl FnOnce(&Repository) -> anyhow::Result<Report> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.run_op_then(op, |_, _, _, _| {}, window, cx);
    }

    /// [`Self::run_op`], then `after` once the outcome is in (before the reload).
    fn run_op_then(
        &mut self,
        op: impl FnOnce(&Repository) -> anyhow::Result<Report> + Send + 'static,
        after: impl FnOnce(&mut Self, bool, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(history) = self.history() else { return };
        let repo = history.repo.clone();
        self.ops_running += 1;
        cx.spawn_in(window, async move |this, cx| {
            let result = cx.background_executor().spawn(async move { op(&repo) }).await;
            this.update_in(cx, |this, window, cx| {
                this.ops_running -= 1;
                after(this, result.is_ok(), window, cx);
                // The watcher reports this operation's own writes a little later: not news.
                this.quiet_until = Some(Instant::now() + OP_QUIET);
                let note = match result {
                    Ok(Report::Done(summary)) => Some(Notification::success(summary)),
                    Ok(Report::Warning(summary)) => Some(Notification::warning(summary)),
                    Ok(Report::Quiet) => None,
                    Ok(Report::Diverged(d, kind)) => {
                        this.open_diverged(d, kind, window, cx);
                        None
                    }
                    Err(e) => Some(Notification::error(format!("{e:#}"))),
                };
                if let Some(note) = note {
                    // Bottom right: the top holds the toolbar and the merge banner's buttons.
                    window.push_notification(note.placement(Anchor::BottomRight), cx);
                }
                this.reload(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Runs a fetch, pull or push: one at a time, cancellable from the toolbar. A cancelled one
    /// is reported as such, not as an error.
    fn run_net(
        &mut self,
        kind: NetKind,
        op: impl FnOnce(&Repository, &Cancel) -> anyhow::Result<String> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.run_net_with(kind, false, op, window, cx);
    }

    /// [`Self::run_net`]; `quiet` reports nothing (an automatic fetch: the reloaded view shows
    /// what it brought, and being offline is not worth a notification every few minutes).
    fn run_net_with(
        &mut self,
        kind: NetKind,
        quiet: bool,
        op: impl FnOnce(&Repository, &Cancel) -> anyhow::Result<String> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.net.is_some() || self.history().is_none() {
            return;
        }
        if kind == NetKind::Fetch {
            self.last_fetch = Some(Instant::now());
        }
        // Only what the user started asks for a password: an automatic fetch fails quietly instead.
        let cancel = if quiet { Cancel::default() } else { Cancel::with_prompts() };
        self.net = Some(NetOp { kind, cancel: cancel.clone() });
        cx.notify();
        self.run_op_then(
            move |repo| match op(repo, &cancel) {
                Ok(_) if quiet => Ok(Report::Quiet),
                Ok(summary) => Ok(Report::Done(summary)),
                Err(e) if e.to_string() == core_git::CANCELLED => {
                    Ok(Report::Warning(format!("{} cancelled", kind.label())))
                }
                Err(e) if quiet => {
                    eprintln!("Automatic fetch failed: {e:#}");
                    Ok(Report::Quiet)
                }
                Err(e) => match e.downcast::<remote::Diverged>() {
                    Ok(d) => Ok(Report::Diverged(d, kind)),
                    Err(e) => match e.downcast::<remote::RebaseStopped>() {
                        Ok(stopped) => Ok(Report::Warning(stopped.to_string())),
                        Err(e) => Err(e),
                    },
                },
            },
            |this, _, _, _| this.net = None,
            window,
            cx,
        );
    }

    fn cancel_net(&mut self, cx: &mut Context<Self>) {
        if let Some(net) = &self.net {
            net.cancel.cancel();
            cx.notify();
        }
    }

    fn fetch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.run_net(NetKind::Fetch, remote::fetch, window, cx);
    }

    fn pull(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.run_net(NetKind::Pull, remote::pull, window, cx);
    }

    /// Pushes the current branch to its upstream; a branch without one is pushed under the same
    /// name to `origin` (or the only remote) after asking.
    fn push(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(history) = self.history() else { return };
        let Some(branch) = history.branch.clone() else { return };
        let has_upstream = history.refs.branches.iter().any(|b| b.name == branch && b.upstream.is_some());
        if has_upstream {
            self.run_net(NetKind::Push, move |repo, cancel| remote::push(repo, &branch, None, cancel), window, cx);
            return;
        }
        let remotes: Vec<&String> = history.refs.remotes.keys().collect();
        let Some(target) = remotes.iter().find(|r| r.as_str() == "origin").or(remotes.first()).map(|r| r.to_string())
        else {
            window.push_notification(
                Notification::error("This repository has no remote to push to").placement(Anchor::BottomRight),
                cx,
            );
            return;
        };
        let title: SharedString = format!("Push '{branch}' to {target}?").into();
        let description: SharedString = format!(
            "'{branch}' is not on a remote yet. It will be pushed as {target}/{branch} and track it from now on."
        )
        .into();
        let workspace = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (workspace, branch, target) = (workspace.clone(), branch.clone(), target.clone());
            alert.title(title.clone()).description(description.clone()).show_cancel(true).ok_text("Push").on_ok(
                move |_, window, cx| {
                    let (branch, target) = (branch.clone(), target.clone());
                    workspace
                        .update(cx, |this, cx| {
                            this.run_net(
                                NetKind::Push,
                                move |repo, cancel| remote::push(repo, &branch, Some(&target), cancel),
                                window,
                                cx,
                            )
                        })
                        .ok();
                    true
                },
            )
        });
    }

    /// A pull or push found the branch and its upstream diverged. Says so, with the upstream's
    /// commits the branch lacks. Where Settings › Advanced allows it, offers the way on (a rebase
    /// for a pull, a force push for a push), behind a box to tick first; else only Close.
    fn open_diverged(&mut self, d: remote::Diverged, kind: NetKind, window: &mut Window, cx: &mut Context<Self>) {
        let p = crate::prefs::get(cx);
        let pushing = kind == NetKind::Push;
        let default_branch = self.history().and_then(|h| h.refs.default_branch.clone());
        let plural = |n: usize| if n == 1 { "commit" } else { "commits" };
        let (title, summary): (SharedString, SharedString) = if pushing {
            (
                format!("Push rejected: {} has commits '{}' lacks", d.upstream, d.branch).into(),
                format!(
                    "{} has {} {} that '{}' doesn't have; '{}' has {} not on the remote yet.",
                    d.upstream,
                    d.remote_only_count,
                    plural(d.remote_only_count),
                    d.branch,
                    d.branch,
                    d.local_only_count
                )
                .into(),
            )
        } else {
            (
                format!("'{}' and {} have diverged", d.branch, d.upstream).into(),
                format!(
                    "{} has {} {} that '{}' doesn't have, and '{}' has {} not on the remote: a pull cannot fast-forward.",
                    d.upstream,
                    d.remote_only_count,
                    plural(d.remote_only_count),
                    d.branch,
                    d.branch,
                    d.local_only_count
                )
                .into(),
            )
        };
        // Why the way on is not offered, if it is not.
        let blocked: Option<SharedString> = if pushing {
            if !p.allow_force_push {
                Some("Pull the remote's commits first (or merge them), then push. Force push is off in Settings › Advanced.".into())
            } else if default_branch.as_deref() == Some(d.branch.as_str()) && !p.allow_force_push_default {
                Some(
                    format!(
                        "'{}' is the repository's default branch: force pushing to it is off in Settings › Advanced.",
                        d.branch
                    )
                    .into(),
                )
            } else {
                None
            }
        } else if !p.allow_pull_rebase {
            Some("Merge or rebase it yourself, then pull again. Pull with rebase is off in Settings › Advanced.".into())
        } else {
            None
        };
        let (risk, consent): (SharedString, SharedString) = if pushing {
            (
                format!(
                    "Force pushing replaces {} with '{}': the {} listed above {} removed from {}. It goes ahead only if \
                     the remote is still where it was fetched (--force-with-lease).",
                    d.upstream,
                    d.branch,
                    plural(d.remote_only_count),
                    if d.remote_only_count == 1 { "is" } else { "are" },
                    d.remote
                )
                .into(),
                format!("I understand these commits will be removed from {}", d.remote).into(),
            )
        } else {
            (
                format!(
                    "Pulling with rebase replays the {} {} of '{}' on top of {}: they get new ids, and a conflict can stop \
                     the rebase partway.",
                    d.local_only_count,
                    plural(d.local_only_count),
                    d.branch,
                    d.upstream
                )
                .into(),
                "I understand my local commits will be rewritten".into(),
            )
        };
        let mut listed: Vec<String> = d.remote_only.clone();
        if d.remote_only_count > listed.len() {
            listed.push(format!("… and {} more", d.remote_only_count - listed.len()));
        }
        // Not ticked at first, and never remembered: each time is a decision of its own.
        let accepted = Rc::new(Cell::new(false));
        let workspace = cx.entity().downgrade();
        let d = Rc::new(d);
        window.open_dialog(cx, move |dialog, _, cx| {
            let theme = cx.theme();
            let (muted, danger, mono_bg) = (theme.muted_foreground, theme.danger, theme.secondary);
            let allowed = blocked.is_none();
            let mut footer = DialogFooter::new()
                .child(Button::new("close").label("Close").on_click(|_, window, cx| window.close_dialog(cx)));
            if allowed {
                let (accepted, workspace, d) = (accepted.clone(), workspace.clone(), d.clone());
                footer = footer.child(
                    Button::new("continue")
                        .label(if pushing { "Force push" } else { "Pull with rebase" })
                        .danger()
                        .disabled(!accepted.get())
                        .on_click(move |_, window, cx| {
                            window.close_dialog(cx);
                            let d = d.clone();
                            workspace
                                .update(cx, |this, cx| {
                                    if pushing {
                                        let (branch, tip) = (d.branch.clone(), d.remote_tip.clone());
                                        this.run_net(
                                            NetKind::Push,
                                            move |repo, cancel| remote::force_push(repo, &branch, &tip, cancel),
                                            window,
                                            cx,
                                        );
                                    } else {
                                        this.run_net(NetKind::Pull, remote::pull_rebase, window, cx);
                                    }
                                })
                                .ok();
                        }),
                );
            }
            let accepted_now = accepted.clone();
            dialog
                .title(title.clone())
                .w(px(560.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(div().text_sm().child(summary.clone()))
                        .when(!listed.is_empty(), |el| {
                            el.child(
                                div()
                                    .max_h(px(180.))
                                    .overflow_hidden()
                                    .p_2()
                                    .rounded(px(6.))
                                    .bg(mono_bg)
                                    .flex()
                                    .flex_col()
                                    .text_xs()
                                    .font_family(crate::style::MONO)
                                    .children(listed.iter().map(|l| div().truncate().child(l.clone()))),
                            )
                        })
                        .map(|el| match &blocked {
                            Some(why) => el.child(div().text_sm().text_color(muted).child(why.clone())),
                            None => el
                                .child(
                                    div()
                                        .p_2()
                                        .rounded(px(6.))
                                        .border_1()
                                        .border_color(danger.opacity(0.5))
                                        .bg(danger.opacity(0.1))
                                        .text_sm()
                                        .child(risk.clone()),
                                )
                                .child(
                                    Checkbox::new("accept-risk")
                                        .label(consent.clone())
                                        .checked(accepted_now.get())
                                        .on_click({
                                            let accepted = accepted_now.clone();
                                            move |checked, window, _| {
                                                accepted.set(*checked);
                                                window.refresh();
                                            }
                                        }),
                                ),
                        }),
                )
                .footer(footer)
        });
    }

    /// Asks for an optional message and whether to include untracked files, then stashes.
    fn open_stash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.history().is_none() {
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Message (optional)"));
        let untracked = Rc::new(Cell::new(false));
        let focused = Rc::new(Cell::new(false));
        let workspace = cx.entity().downgrade();
        let save: Rc<dyn Fn(&mut Window, &mut App)> = {
            let (input, untracked) = (input.clone(), untracked.clone());
            Rc::new(move |window, cx| {
                let (message, untracked) = (input.read(cx).value().to_string(), untracked.get());
                workspace
                    .update(cx, |this, cx| {
                        this.run_op(
                            move |repo| {
                                Ok(match stash::save(repo, &message, untracked)? {
                                    Some(summary) => Report::Done(summary),
                                    None => Report::Warning("No local changes to stash".into()),
                                })
                            },
                            window,
                            cx,
                        )
                    })
                    .ok();
            })
        };
        window.open_dialog(cx, move |dialog, window, cx| {
            if !focused.replace(true) {
                input.focus_handle(cx).focus(window, cx);
            }
            let muted = cx.theme().muted_foreground;
            let (on_ok, on_save, untracked_now) = (save.clone(), save.clone(), untracked.clone());
            dialog
                .title("Stash local changes")
                .w(px(440.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(Input::new(&input))
                        .child(
                            div()
                                .text_sm()
                                .text_color(muted)
                                .child("Saves the uncommitted changes aside and cleans the working tree."),
                        )
                        .child(
                            Checkbox::new("untracked")
                                .label("Include untracked files")
                                .checked(untracked.get())
                                .on_click(move |checked, window, _| {
                                    untracked_now.set(*checked);
                                    window.refresh();
                                }),
                        ),
                )
                .on_ok(move |_, window, cx| {
                    on_ok(window, cx);
                    true
                })
                .footer(
                    DialogFooter::new()
                        .child(Button::new("cancel").label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)))
                        .child(Button::new("stash").primary().label("Stash").on_click(move |_, window, cx| {
                            on_save(window, cx);
                            window.close_dialog(cx);
                        })),
                )
        });
    }

    pub(crate) fn apply_stash(&mut self, index: usize, pop: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.run_op(move |repo| stash::apply(repo, index, pop).map(Report::Done), window, cx);
    }

    /// Dropping loses the stashed changes, so it asks first.
    pub(crate) fn confirm_drop_stash(
        &mut self,
        index: usize,
        message: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let workspace = cx.entity().downgrade();
        let title: SharedString = format!("Drop stash@{{{index}}}?").into();
        let description: SharedString = format!("\"{message}\" will be deleted with its changes.").into();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let workspace = workspace.clone();
            alert
                .title(title.clone())
                .description(description.clone())
                .show_cancel(true)
                .ok_text("Drop")
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, window, cx| {
                    workspace
                        .update(cx, |this, cx| {
                            this.run_op(move |repo| stash::drop(repo, index).map(Report::Done), window, cx)
                        })
                        .ok();
                    true
                })
        });
    }

    pub(crate) fn checkout(&mut self, target: CheckoutTarget, window: &mut Window, cx: &mut Context<Self>) {
        self.run_op(move |repo| ops::checkout(repo, &target).map(Report::Done), window, cx);
    }

    fn reset(&mut self, id: String, mode: ResetMode, window: &mut Window, cx: &mut Context<Self>) {
        self.run_op(move |repo| ops::reset(repo, &id, mode).map(Report::Done), window, cx);
    }

    /// Merges `rev` (shown as `name`) into the current branch.
    pub(crate) fn merge(
        &mut self,
        rev: String,
        name: String,
        no_ff: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.run_op(
            move |repo| {
                Ok(match merge::merge(repo, &rev, no_ff)? {
                    MergeOutcome::UpToDate => Report::Done(format!("Already up to date with {name}")),
                    MergeOutcome::FastForward => Report::Done(format!("Fast-forwarded to {name}")),
                    MergeOutcome::Merged => Report::Done(format!("Merged {name}")),
                    MergeOutcome::Conflicts(files) => Report::Warning(format!(
                        "Merging {name} stopped on {} conflicted file{}",
                        files.len(),
                        if files.len() == 1 { "" } else { "s" }
                    )),
                })
            },
            window,
            cx,
        );
    }

    pub(crate) fn take_side(&mut self, path: String, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        self.run_op(move |repo| merge::take_side(repo, &path, side).map(|_| Report::Quiet), window, cx);
    }

    pub(crate) fn mark_resolved(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        self.run_op(move |repo| merge::mark_resolved(repo, &path).map(|_| Report::Quiet), window, cx);
    }

    pub(crate) fn commit_merge(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.run_op(|repo| merge::commit(repo).map(|_| Report::Done("Merge committed".into())), window, cx);
    }

    /// Opens a conflicted file in the app the OS associates with it, to resolve it by hand.
    /// Copies a file's full path on disk (`path` is its path in the repository).
    pub(crate) fn copy_full_path(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(history) = self.history() else { return };
        // Git's paths use `/`; on Windows the copy is a Windows path.
        let path = if cfg!(windows) { path.replace('/', "\\") } else { path.to_owned() };
        let full = history.repo.root.join(&path).display().to_string();
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(full));
        // The note names the file: a full path cut short would hide it.
        let name = path.rsplit(['/', '\\']).next().unwrap_or(&path);
        window.push_notification(
            Notification::info(format!("Copied the full path of {name}")).placement(Anchor::BottomRight),
            cx,
        );
    }

    pub(crate) fn open_file(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(history) = self.history() else { return };
        if let Err(e) = open::that_detached(history.repo.root.join(path)) {
            let note = Notification::error(format!("Cannot open {path}: {e}")).placement(Anchor::BottomRight);
            window.push_notification(note, cx);
        }
    }

    /// Aborting throws away the conflict resolutions made so far, so it asks first.
    pub(crate) fn confirm_abort_merge(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let workspace = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let workspace = workspace.clone();
            alert
                .title("Abort the merge?")
                .description(
                    "The branch goes back to where it was before the merge. Conflict resolutions made so far are lost.",
                )
                .show_cancel(true)
                .ok_text("Abort merge")
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, window, cx| {
                    workspace
                        .update(cx, |this, cx| {
                            this.run_op(
                                |repo| merge::abort(repo).map(|_| Report::Done("Merge aborted".into())),
                                window,
                                cx,
                            )
                        })
                        .ok();
                    true
                })
        });
    }

    /// Below everything: what is running (a merge, a rebase, a fetch…), a gone upstream, and how
    /// many commits the history has.
    fn status_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let history = self.history()?.clone();
        let (muted, foreground, primary, border) =
            (cx.theme().muted_foreground, cx.theme().foreground, cx.theme().primary, cx.theme().border);
        // The branch, its distance from the upstream and the changed files show in the toolbar
        // and the sidebar already: here only what is going on, and the size of the history.
        let _ = foreground;
        let mut left: Vec<AnyElement> = Vec::new();
        if let Some(up) =
            history.refs.branches.iter().find(|b| b.is_head && b.upstream_gone).and_then(|b| b.upstream.clone())
        {
            left.push(div().text_color(style_warning(cx)).child(format!("{up} is gone")).into_any_element());
        }
        if history.merge.is_some() {
            left.push(div().text_color(style_warning(cx)).child("merging").into_any_element());
        }
        if history.rebase.is_some() {
            left.push(div().text_color(style_warning(cx)).child("rebasing").into_any_element());
        }
        if let Some(net) = &self.net {
            let doing = match net.kind {
                NetKind::Fetch => "Fetching…",
                NetKind::Pull => "Pulling…",
                NetKind::Push => "Pushing…",
            };
            left.push(div().text_color(primary).child(doing).into_any_element());
        }
        let n = history.commits.len();
        let commits = format!(
            "{}{} commit{}",
            group_digits(n),
            if history.complete { "" } else { "+" },
            if n == 1 && history.complete { "" } else { "s" }
        );
        let separated: Vec<AnyElement> = left
            .into_iter()
            .enumerate()
            .flat_map(|(i, el)| {
                let dot = (i > 0).then(|| div().opacity(0.5).child("·").into_any_element());
                dot.into_iter().chain(std::iter::once(el))
            })
            .collect();
        Some(
            div()
                .flex_none()
                .h(px(26.))
                .px_3()
                .flex()
                .items_center()
                .gap_2()
                .border_t_1()
                .border_color(border)
                .text_xs()
                .text_color(muted)
                .children(separated)
                .child(div().flex_1())
                .child(commits)
                .into_any_element(),
        )
    }

    /// Shown before a repository is opened: what the app is, how to start, and the repositories
    /// opened before.
    fn welcome(&self, git_status: SharedString, cx: &mut Context<Self>) -> AnyElement {
        let (muted, hover, primary) = (cx.theme().muted_foreground, cx.theme().list_hover, cx.theme().primary);
        let recent: Vec<_> = self
            .repo_list
            .repos
            .iter()
            .take(8)
            .enumerate()
            .map(|(ix, path)| {
                let name = repo_list::name(path);
                let open = path.clone();
                div()
                    .id(("welcome-repo", ix))
                    .h(px(42.))
                    .px_3()
                    .rounded(px(crate::style::ROW_RADIUS + 1.))
                    .flex()
                    .items_center()
                    .gap_3()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .child(crate::style::avatar(&name, 26., cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().truncate().font_weight(gpui_kit::FontWeight::MEDIUM).child(name))
                            .child(div().truncate().text_xs().text_color(muted).child(path.display().to_string())),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.open(open.clone(), cx)))
            })
            .collect();
        let has_recent = !recent.is_empty();
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(440.))
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .size(px(44.))
                                    .rounded(px(10.))
                                    .bg(primary.opacity(0.15))
                                    .text_color(primary)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(gpui_kit::component::Icon::new(IconName::FolderGit2).size(px(24.))),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div().text_xl().font_weight(gpui_kit::FontWeight::SEMIBOLD).child("HimekoGit"),
                                    )
                                    .child(div().text_sm().text_color(muted).child(git_status)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                Button::new("welcome-open")
                                    .primary()
                                    .icon(IconName::FolderOpen)
                                    .label("Open a repository…")
                                    .on_click(cx.listener(|this, _, _, cx| this.prompt_open(cx))),
                            )
                            .child(
                                Button::new("welcome-clone")
                                    .icon(IconName::FolderDown)
                                    .label("Clone a repository…")
                                    .disabled(self.is_cloning())
                                    .on_click(cx.listener(|this, _, window, cx| this.open_clone_dialog(window, cx))),
                            ),
                    )
                    .when(has_recent, |d| {
                        d.child(
                            div()
                                .mt_2()
                                .text_xs()
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(muted)
                                .child("Recent"),
                        )
                        .child(div().flex().flex_col().gap_0p5().children(recent))
                    }),
            )
            .into_any_element()
    }

    /// Fetch, Pull, Push and Stash. While a fetch, pull or push runs, its own button spins and
    /// reads Cancel, stopping it when clicked: no button comes or goes, so nothing shifts.
    fn remote_buttons(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let history = self.history();
        let loaded = history.is_some_and(|h| !h.commits.is_empty());
        let head = history.and_then(|h| h.refs.branches.iter().find(|b| b.is_head));
        let running = self.net.as_ref().map(|n| n.kind);
        let busy = running.is_some();
        let cancelling = self.net.as_ref().is_some_and(|n| n.cancel.is_cancelled());
        let behind = head.map_or(0, |b| b.behind);
        let ahead = head.map_or(0, |b| b.ahead);
        let cancel_button = |id, icon, label, badge, cx: &mut Context<Self>| {
            tool_button(id, icon, label, badge, true, cx)
                .tooltip(format!("Stop the running {}", label.to_ascii_lowercase()))
                .disabled(cancelling)
                // The button that started it is Cancel now: the second click of a double click
                // would stop what the first just started.
                .on_click(cx.listener(|this, event: &gpui_kit::ClickEvent, _, cx| {
                    if event.click_count() <= 1 {
                        this.cancel_net(cx);
                    }
                }))
                .into_any_element()
        };
        let fetch = if running == Some(NetKind::Fetch) {
            cancel_button("fetch", IconName::CloudDownload, "Fetch", None, cx)
        } else {
            tool_button("fetch", IconName::CloudDownload, "Fetch", None, false, cx)
                .tooltip("Fetch every remote and prune deleted branches (Ctrl+Shift+F)")
                .disabled(!loaded || busy)
                .on_click(cx.listener(|this, _, window, cx| this.fetch(window, cx)))
                .into_any_element()
        };
        let pull = if running == Some(NetKind::Pull) {
            cancel_button("pull", IconName::ArrowDownToLine, "Pull", Some(behind), cx)
        } else {
            tool_button("pull", IconName::ArrowDownToLine, "Pull", Some(behind), false, cx)
                .tooltip(if behind > 0 {
                    format!("Fast-forward by {behind} commit{} from the upstream", if behind == 1 { "" } else { "s" })
                } else {
                    "Fast-forward the current branch to its upstream".to_owned()
                })
                .disabled(!loaded || busy || head.is_none())
                .on_click(cx.listener(|this, _, window, cx| this.pull(window, cx)))
                .into_any_element()
        };
        let push = if running == Some(NetKind::Push) {
            cancel_button("push", IconName::ArrowUpFromLine, "Push", Some(ahead), cx)
        } else {
            tool_button("push", IconName::ArrowUpFromLine, "Push", Some(ahead), false, cx)
                .tooltip(if ahead > 0 {
                    format!("Push {ahead} commit{} to the upstream", if ahead == 1 { "" } else { "s" })
                } else {
                    "Push the current branch to its upstream".to_owned()
                })
                .disabled(!loaded || busy || head.is_none())
                .on_click(cx.listener(|this, _, window, cx| this.push(window, cx)))
                .into_any_element()
        };
        let stash = tool_button("stash", IconName::Archive, "Stash", None, false, cx)
            .tooltip("Save the local changes aside")
            .disabled(!loaded)
            .on_click(cx.listener(|this, _, window, cx| this.open_stash(window, cx)))
            .into_any_element();
        vec![fetch, pull, push, stash]
    }

    /// Asks for the name of a new branch at `start` (a commit id; default: the selected commit,
    /// else HEAD), and whether to switch to it.
    pub(crate) fn open_new_branch(&mut self, start: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(history) = self.history() else { return };
        let start = start.or_else(|| self.selected.map(|ix| history.commits[ix].id.clone()));
        let (start, from): (String, SharedString) = match start {
            Some(id) => {
                let subject =
                    history.commits.iter().find(|c| c.id == id).map(|c| c.subject.clone()).unwrap_or_default();
                let from = format!("From {} {subject}", &id[..id.len().min(8)]).into();
                (id, from)
            }
            None => ("HEAD".to_owned(), "From HEAD".into()),
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Branch name"));
        let switch = Rc::new(Cell::new(true));
        let focused = Rc::new(Cell::new(false));
        let workspace = cx.entity().downgrade();
        // Creates the branch unless the name is empty; true when the dialog may close.
        let create: Rc<dyn Fn(&mut Window, &mut App) -> bool> = {
            let (input, switch) = (input.clone(), switch.clone());
            Rc::new(move |window, cx| {
                let name = input.read(cx).value().trim().to_owned();
                if name.is_empty() {
                    return false;
                }
                let (start, switch) = (start.clone(), switch.get());
                workspace
                    .update(cx, |this, cx| {
                        this.run_op(
                            move |repo| ops::create_branch(repo, &name, &start, switch).map(Report::Done),
                            window,
                            cx,
                        )
                    })
                    .ok();
                true
            })
        };
        window.open_dialog(cx, move |dialog, window, cx| {
            if !focused.replace(true) {
                input.focus_handle(cx).focus(window, cx);
            }
            let muted = cx.theme().muted_foreground;
            let on_ok = create.clone();
            let on_create = create.clone();
            let switch_now = switch.clone();
            dialog
                .title("New branch")
                .w(px(440.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(Input::new(&input))
                        .child(div().text_sm().text_color(muted).truncate().child(from.clone()))
                        .child(
                            Checkbox::new("switch").label("Check out the new branch").checked(switch.get()).on_click(
                                move |checked, window, _| {
                                    switch_now.set(*checked);
                                    window.refresh();
                                },
                            ),
                        ),
                )
                .on_ok(move |_, window, cx| on_ok(window, cx))
                .footer(
                    DialogFooter::new()
                        .child(Button::new("cancel").label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)))
                        .child(Button::new("create").primary().label("Create").on_click(move |_, window, cx| {
                            if on_create(window, cx) {
                                window.close_dialog(cx);
                            }
                        })),
                )
        });
    }

    fn current_path(&self) -> Option<&std::path::Path> {
        if let Some(path) = &self.opening {
            return Some(path);
        }
        match &self.state {
            State::Loaded(h) => Some(&h.repo.root),
            State::Loading(path) => Some(path),
            _ => None,
        }
    }

    /// The repositories opened before; click opens one, right-click shows it in the file manager,
    /// copies its path or removes it from the list.
    fn repo_column(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let current = self.current_path();
        let rows = self.repo_list.repos.iter().enumerate().map(|(ix, path)| {
            let is_current = current.is_some_and(|c| repo_list::same_path(c, path));
            let exists = self.repo_list.exists(path);
            let pinned = self.repo_list.is_pinned(path);
            let drop_hint = theme.primary.opacity(0.25);
            let (open, remove, tip) = (path.clone(), path.clone(), path.display().to_string());
            let workspace = cx.entity().downgrade();
            let name = repo_list::name(path);
            div()
                .id(("repo", ix))
                .h(px(30.))
                .mx_1()
                .px_2()
                .rounded(px(crate::style::ROW_RADIUS))
                .flex()
                .items_center()
                .gap_2()
                .text_sm()
                .cursor_pointer()
                .when(is_current, |d| d.bg(theme.list_active).font_weight(gpui_kit::FontWeight::SEMIBOLD))
                .when(!is_current, |d| d.hover(|s| s.bg(theme.list_hover)))
                .when(!exists, |d| d.text_color(theme.muted_foreground).opacity(0.6))
                // Dragged onto another row, it takes that row's place.
                .on_drag(repo_tabs::RowDrag(path.clone()), {
                    let name = gpui_kit::SharedString::from(name.clone());
                    move |_, _, _, cx| gpui_kit::AppContext::new(cx, |_| repo_tabs::DragGhost(name.clone()))
                })
                .drag_over::<repo_tabs::RowDrag>(move |s, _, _, _| s.bg(drop_hint))
                .on_drop(cx.listener(move |this, d: &repo_tabs::RowDrag, _, cx| {
                    this.repo_list.move_repo(&d.0, ix);
                    cx.notify();
                }))
                .child(crate::style::avatar(&name, 20., cx))
                .child(div().flex_1().min_w_0().truncate().child(name))
                .tooltip(move |window, cx| {
                    let text = if exists { tip.clone() } else { format!("{tip} (not found)") };
                    Tooltip::new(text).build(window, cx)
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    if !this.current_path().is_some_and(|c| repo_list::same_path(c, &open)) {
                        this.open(open.clone(), cx);
                    }
                    this.set_copy_target(CopyTarget::Path(open.clone()), window, cx);
                }))
                .context_menu(move |menu, _, cx| {
                    let (reveal, copied) = (remove.clone(), remove.display().to_string());
                    let (copier, cleaner, pinner, workspace, remove) =
                        (workspace.clone(), workspace.clone(), workspace.clone(), workspace.clone(), remove.clone());
                    let pin = remove.clone();
                    // Only for the open repository: its branches are the ones read.
                    let gone = is_current && workspace.upgrade().is_some_and(|w| w.read(cx).has_gone_branches());
                    menu.item(
                        PopupMenuItem::new(if cfg!(target_os = "macos") {
                            "Show in Finder"
                        } else if cfg!(windows) {
                            "Show in Explorer"
                        } else {
                            "Show in folder"
                        })
                        .disabled(!exists)
                        .on_click(move |_, _, cx| cx.reveal_path(&reveal)),
                    )
                    .item(PopupMenuItem::new("Copy path").on_click(move |_, window, cx| {
                        copier.update(cx, |this, cx| this.copy(copied.clone(), window, cx)).ok();
                    }))
                    .separator()
                    .item(PopupMenuItem::new(if pinned { "Unpin from tabs" } else { "Pin to tabs" }).on_click(
                        move |_, _, cx| {
                            pinner.update(cx, |this, cx| this.set_pinned(pin.clone(), !pinned, cx)).ok();
                        },
                    ))
                    .when(is_current, |menu| {
                        menu.separator().item(PopupMenuItem::new("Clean up gone branches…").disabled(!gone).on_click(
                            move |_, window, cx| {
                                cleaner.update(cx, |this, cx| this.clean_gone_branches(window, cx)).ok();
                            },
                        ))
                    })
                    .separator()
                    .item(PopupMenuItem::new("Remove from list").on_click(move |_, _, cx| {
                        workspace
                            .update(cx, |this, cx| {
                                this.repo_list.remove(&remove);
                                cx.notify();
                            })
                            .ok();
                    }))
                })
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(30.))
                    .pl_3()
                    .pr_1()
                    .flex()
                    .items_center()
                    .text_xs()
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .text_color(theme.muted_foreground)
                    .child(div().flex_1().child("REPOSITORIES"))
                    .child(
                        Button::new("add-repo")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Plus)
                            .tooltip("Open a repository")
                            .on_click(cx.listener(|this, _, _, cx| this.prompt_open(cx))),
                    ),
            )
            .child(div().id("repos").flex_1().min_h_0().overflow_y_scroll().children(rows))
            .children(self.repo_list.repos.is_empty().then(|| {
                div()
                    .px_3()
                    .py_2()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("Repositories you open are listed here.")
            }))
    }

    /// A hard reset discards work, so it asks first, saying whether there is any to lose.
    fn confirm_hard_reset(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(history) = self.history() else { return };
        let target = history.branch.clone().map_or_else(|| "HEAD".to_owned(), |b| format!("'{b}'"));
        let local_changes = ops::has_local_changes(&history.repo).unwrap_or(true);
        let description: SharedString = format!(
            "{target} will point at {}.{}",
            &id[..id.len().min(8)],
            if local_changes {
                " Your uncommitted changes to tracked files will be lost. Untracked files are kept."
            } else {
                " Commits after it that no other branch contains will only be reachable from the reflog."
            }
        )
        .into();
        let title: SharedString = format!("Hard reset {target}?").into();
        let workspace = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (workspace, id) = (workspace.clone(), id.clone());
            alert
                .title(title.clone())
                .description(description.clone())
                .show_cancel(true)
                .ok_text("Reset")
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, window, cx| {
                    let id = id.clone();
                    workspace.update(cx, |this, cx| this.reset(id, ResetMode::Hard, window, cx)).ok();
                    true
                })
        });
    }

    /// Keeps the shown stash after a reload when it is still there (its number may have changed);
    /// false when no stash was shown or it is gone.
    fn keep_stash(&mut self, history: &History) -> bool {
        let Some(shown) = &self.stash else { return false };
        match history.refs.stashes.iter().find(|s| s.id == shown.id) {
            Some(now) => {
                self.stash = Some(now.clone());
                true
            }
            None => false,
        }
    }

    /// Selects commit `id` at its (possibly new) place in `history`, keeping its details and diff
    /// when it is the one already shown; false when it is not shown.
    fn reselect(&mut self, history: &History, id: &str, cx: &mut Context<Self>) -> bool {
        let Some(ix) = history.commits.iter().position(|c| c.id == id) else { return false };
        if matches!(&self.details, Pending::Loaded(d) if d.id == id) {
            self.selected = Some(ix);
            self.shown_commit = Some(history.commits[ix].clone());
        } else {
            self.clear_selection();
            self.select_commit(ix, cx);
        }
        true
    }

    /// Expands a collapsed merge in the history, or collapses an expanded one.
    fn toggle_merge(&mut self, id: String, cx: &mut Context<Self>) {
        if !self.expanded.remove(&id) {
            self.expanded.insert(id.clone());
        }
        self.refold(Some(id), None, cx);
    }

    /// Lays the history out again with the current expanded merges, off the UI thread. With
    /// `reveal`, first expands the merges hiding that commit, then selects and shows it. Otherwise
    /// the selection stays, or moves to `toggled` (a merge) when the selected commit got hidden.
    fn refold(&mut self, toggled: Option<String>, reveal: Option<String>, cx: &mut Context<Self>) {
        let Some(history) = self.history() else { return };
        let pager = history.pager();
        let selected = self.selected.map(|ix| history.commits[ix].id.clone());
        let mut expanded = self.expanded.clone();
        let reveal_id = reveal.clone();
        self._refold = Some(cx.spawn(async move |this, cx| {
            let (batch, expanded) = cx
                .background_executor()
                .spawn(async move {
                    let batch = History::refold(&pager, &mut expanded, reveal_id.as_deref());
                    (batch, expanded)
                })
                .await;
            this.update(cx, |this, cx| {
                this._refold = None;
                this.expanded = expanded;
                let Some(history) = this.state_history_mut() else { return };
                match batch {
                    Ok(batch) => history.append(batch),
                    Err(e) => eprintln!("Cannot lay the history out: {e:#}"),
                }
                let Some(history) = this.history().cloned() else { return };
                // The shown stash's base: brought into view, not selected.
                let reveal = match reveal.clone() {
                    Some(id) if this.revealing.as_ref() == Some(&id) => {
                        this.revealing = None;
                        if let Some(ix) = history.commits.iter().position(|c| c.id == id) {
                            this.commit_scroll.scroll_to_item(ix, ScrollStrategy::Center);
                        }
                        None
                    }
                    other => other,
                };
                let had_selection = selected.is_some();
                let target = reveal.clone().or(selected).into_iter().chain(toggled);
                let mut kept = None;
                for id in target {
                    if this.reselect(&history, &id, cx) {
                        kept = Some(id);
                        break;
                    }
                }
                // Nothing was selected (a stash may be shown): nothing to let go.
                if kept.is_none() && (had_selection || reveal.is_some()) {
                    this.clear_selection();
                }
                if reveal.is_some()
                    && kept == reveal
                    && let Some(ix) = this.selected
                {
                    this.commit_scroll.scroll_to_item(ix, ScrollStrategy::Center);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Folds or unfolds a sidebar section.
    pub(crate) fn toggle_section(&mut self, key: String, cx: &mut Context<Self>) {
        if !self.collapsed.remove(&key) {
            self.collapsed.insert(key);
        }
        cx.notify();
    }

    /// Selects the commit `id` (a ref's target) and scrolls the history to it.
    pub(crate) fn jump_to_commit(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(history) = self.history() else { return };
        let Some(ix) = history.commits.iter().position(|c| c.id == id) else {
            if history.was_read(id) {
                // Hidden behind a collapsed merge: expand it.
                self.refold(None, Some(id.to_owned()), cx);
            } else {
                // Not read yet (an old tag, say): read on until it shows up.
                self.load_more(Some(id.to_owned()), cx);
            }
            return;
        };
        if self.revealing.as_deref() == Some(id) {
            self.revealing = None;
        } else {
            self.select_commit(ix, cx);
        }
        self.commit_scroll.scroll_to_item(ix, ScrollStrategy::Center);
        cx.notify();
    }

    fn clear_selection(&mut self) {
        self.selected = None;
        self.shown_commit = None;
        self.details = Pending::None;
        self.stash = None;
        self.compare = None;
        self.revealing = None;
        self.selected_file = None;
        self.file_rows = Rc::default();
        self.diff = Pending::None;
        self._details_load = None;
        self._diff_load = None;
    }

    fn prompt_open(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await
                && let Some(path) = paths.into_iter().next()
            {
                this.update(cx, |this, cx| this.open(path, cx)).ok();
            }
        })
        .detach();
    }

    fn select_commit(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(history) = self.history() else { return };
        if self.selected == Some(ix) {
            return;
        }
        let repo = history.repo.clone();
        let commit = history.commits[ix].clone();
        let id = commit.id.clone();
        // The previous commit's details and diff stay on screen until the new ones are all read,
        // then everything changes in one frame: nothing goes blank in between.
        self.selected = Some(ix);
        self.revealing = None;
        self.compare = None;
        self.read_details(move |repo| details::load(repo, &id), repo, Some(commit), None, cx);
    }

    /// Shows `stash@{index}` below the history: its message, files and diffs. The selected commit,
    /// if any, is let go.
    pub(crate) fn show_stash(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(history) = self.history() else { return };
        let Some(shown) = history.refs.stashes.iter().find(|s| s.index == index).cloned() else { return };
        if self.selected.is_none() && self.stash.as_ref().is_some_and(|s| s.id == shown.id) {
            return;
        }
        let repo = history.repo.clone();
        self.selected = None;
        self.compare = None;
        // The commit it was made on is brought into view (and marked), not selected.
        let base = shown.base.clone();
        self.revealing = Some(base.clone());
        let read = shown.clone();
        self.read_details(move |repo| stash::details(repo, &read), repo, None, Some(shown), cx);
        self.jump_to_commit(&base, cx);
    }

    /// Reads, off the UI thread, the details `load` gives with their file tree and first diff,
    /// then shows them all at once with `commit` or `stash` as what they belong to.
    fn read_details(
        &mut self,
        load: impl FnOnce(&Repository) -> anyhow::Result<CommitDetails> + Send + 'static,
        repo: Repository,
        commit: Option<std::sync::Arc<Commit>>,
        stash: Option<Stash>,
        cx: &mut Context<Self>,
    ) {
        let folded = self.folded_dirs.clone();
        let wanted = self.pending_file.take();
        let dark = crate::style::is_dark(cx);
        let options = self.diff_options();
        self._diff_load = None;
        cx.notify();
        self._details_load = Some(cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    let d = load(&repo)?;
                    let rows = file_tree::rows(d.files.iter().map(|f| f.path.as_str()), &folded);
                    // The wanted file, else the first in the tree (not in git's order).
                    let first = wanted.and_then(|path| d.files.iter().position(|f| f.path == path)).or_else(|| {
                        rows.iter().find_map(|r| match r {
                            TreeRow::File { index, .. } => Some(*index),
                            TreeRow::Folder { .. } => None,
                        })
                    });
                    let diff = first.map(|ix| {
                        let file = &d.files[ix];
                        read_diff(&repo, &d, file, options, dark)
                    });
                    anyhow::Ok((d, rows, first, diff))
                })
                .await;
            this.update(cx, |this, cx| {
                this.shown_commit = commit;
                this.stash = stash;
                this.diff_scroll = UniformListScrollHandle::new();
                match loaded {
                    Ok((d, rows, first, diff)) => {
                        this.details = Pending::Loaded(Rc::new(d));
                        this.file_rows = Rc::new(rows);
                        this.selected_file = first;
                        this.diff = match diff {
                            Some(Ok(diff)) => Pending::Loaded(Rc::new(diff)),
                            Some(Err(e)) => Pending::Failed(format!("{e:#}").into()),
                            None => Pending::None,
                        };
                    }
                    Err(e) => {
                        this.details = Pending::Failed(format!("{e:#}").into());
                        this.file_rows = Rc::default();
                        this.selected_file = None;
                        this.diff = Pending::None;
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn update_file_rows(&mut self) {
        self.file_rows = Rc::new(match &self.details {
            Pending::Loaded(d) => file_tree::rows(d.files.iter().map(|f| f.path.as_str()), &self.folded_dirs),
            _ => Vec::new(),
        });
    }

    fn toggle_folder(&mut self, path: String, cx: &mut Context<Self>) {
        if !self.folded_dirs.remove(&path) {
            self.folded_dirs.insert(path);
        }
        self.update_file_rows();
        cx.notify();
    }

    fn select_file(&mut self, ix: usize, cx: &mut Context<Self>) {
        let (Some(history), Pending::Loaded(details)) = (self.history(), &self.details) else { return };
        let repo = history.repo.clone();
        let (details, file) = (CommitDetails::clone(details), details.files[ix].clone());
        // The file is marked at once; the previous diff stays until the new one is read.
        self.selected_file = Some(ix);
        let dark = crate::style::is_dark(cx);
        let options = self.diff_options();
        let same_file = matches!(&self.diff, Pending::Loaded(d) if d.path == file.path);
        cx.notify();
        self._diff_load = Some(cx.spawn(async move |this, cx| {
            let result =
                cx.background_executor().spawn(async move { read_diff(&repo, &details, &file, options, dark) }).await;
            this.update(cx, |this, cx| {
                // The same file read again (whitespace shown or not): it keeps its place.
                if !same_file {
                    this.diff_scroll = UniformListScrollHandle::new();
                }
                this.diff = match result {
                    Ok(d) => Pending::Loaded(Rc::new(d)),
                    Err(e) => Pending::Failed(format!("{e:#}").into()),
                };
                cx.notify();
            })
            .ok();
        }));
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let repo_list = crate::prefs::get(cx).repo_list;
        let theme = cx.theme();
        let (title, detail): (SharedString, Option<SharedString>) = match &self.state {
            _ if self.opening.is_some() => {
                let path = self.opening.as_deref().unwrap_or_else(|| std::path::Path::new(""));
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                (name.into(), Some("Loading…".into()))
            }
            State::Loaded(h) => (h.repo.name().into(), Some(head_label(h).into())),
            State::Loading(path) => ("Loading…".into(), Some(path.display().to_string().into())),
            _ => ("HimekoGit".into(), None),
        };
        // The repository and branch in a box at the middle; left and right take equal room so it
        // stays centered.
        let center_content = div()
            .min_w(px(260.))
            .max_w(px(420.))
            .px_4()
            .py_0p5()
            .flex()
            .flex_col()
            .items_center()
            .relative()
            .child(div().truncate().font_weight(gpui_kit::FontWeight::SEMIBOLD).child(title))
            // A caret: the box opens the branch list.
            .when(matches!(&self.state, State::Loaded(_)), |d| {
                d.child(
                    div()
                        .absolute()
                        .right(px(10.))
                        .top_0()
                        .bottom_0()
                        .flex()
                        .items_center()
                        .text_color(theme.muted_foreground)
                        .child(gpui_kit::component::Icon::new(IconName::ChevronDown).size(px(14.))),
                )
            })
            .children(detail.map(|d| {
                let branch_icon = matches!(&self.state, State::Loaded(_))
                    .then(|| gpui_kit::component::Icon::new(IconName::GitBranch).size(px(12.)));
                div()
                    .max_w_full()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .children(branch_icon)
                    .child(div().truncate().child(d))
            }));
        // Click: the local branches, to switch to one.
        let center = match self.history() {
            Some(history) => {
                let branches: Vec<(String, bool)> =
                    history.refs.branches.iter().map(|b| (b.name.clone(), b.is_head)).collect();
                // The other repositories opened before, to switch to (the repository list is
                // usually hidden).
                let current = history.repo.root.clone();
                let repos: Vec<(PathBuf, String)> = self
                    .repo_list
                    .repos
                    .iter()
                    .filter(|p| self.repo_list.exists(p) && !repo_list::same_path(p, &current))
                    .map(|p| (p.clone(), repo_list::name(p)))
                    .collect();
                let workspace = cx.entity().downgrade();
                let current_pinned = self.repo_list.is_pinned(&current);
                Button::new("branch-picker")
                    .ghost()
                    .bg(theme.secondary)
                    .h(px(40.))
                    .child(center_content)
                    .tooltip("Switch branch or repository")
                    .dropdown_menu_with_anchor(Anchor::TopCenter, move |mut menu, _, _| {
                        menu = menu.scrollable(true).max_h(px(480.)).label("Switch to branch");
                        if branches.is_empty() {
                            menu = menu.item(PopupMenuItem::new("No local branches").disabled(true));
                        }
                        for (name, is_head) in &branches {
                            let (workspace, target) = (workspace.clone(), CheckoutTarget::Branch(name.clone()));
                            menu = menu.item(
                                PopupMenuItem::new(name.clone()).checked(*is_head).disabled(*is_head).on_click(
                                    move |_, window, cx| {
                                        let target = target.clone();
                                        workspace.update(cx, |this, cx| this.checkout(target, window, cx)).ok();
                                    },
                                ),
                            );
                        }
                        if !repos.is_empty() {
                            menu = menu.separator().label("Switch to repository");
                            for (path, name) in &repos {
                                let (workspace, path) = (workspace.clone(), path.clone());
                                menu = menu.item(PopupMenuItem::new(name.clone()).on_click(move |_, _, cx| {
                                    workspace.update(cx, |this, cx| this.open(path.clone(), cx)).ok();
                                }));
                            }
                        }
                        // Tabs of pinned repositories, also while the repository list is hidden.
                        let (pinner, pin) = (workspace.clone(), current.clone());
                        menu.separator().item(
                            PopupMenuItem::new(if current_pinned {
                                "Unpin this repository from tabs"
                            } else {
                                "Pin this repository to tabs"
                            })
                            .on_click(move |_, _, cx| {
                                pinner.update(cx, |this, cx| this.set_pinned(pin.clone(), !current_pinned, cx)).ok();
                            }),
                        )
                    })
                    .into_any_element()
            }
            None => center_content.rounded(theme.radius).bg(theme.secondary).into_any_element(),
        };
        let new_branch = tool_button("new-branch", IconName::GitBranchPlus, "Branch", None, false, cx)
            .tooltip("New branch at the selected commit (Ctrl+B)")
            .disabled(self.history().is_none_or(|h| h.commits.is_empty()))
            .on_click(cx.listener(|this, _, window, cx| this.open_new_branch(None, window, cx)));
        // The frame's colour (and the user's picture) shows through the bar.
        let bar_bg = gpui_kit::transparent_black();
        let content = div()
            .flex_1()
            .h_full()
            .pr_2()
            .flex()
            .items_center()
            .gap_3()
            // Controls occlude the bar's drag area: on Windows the bar is a caption region, which
            // would otherwise take the clicks meant for the buttons on it. The gaps between them
            // still move the window.
            .child(
                div().flex_1().flex().items_center().child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .occlude()
                        .child(
                            Button::new("sidebar")
                                .ghost()
                                .icon(if repo_list { IconName::PanelLeftClose } else { IconName::PanelLeftOpen })
                                .tooltip(if repo_list {
                                    "Hide the repository list"
                                } else {
                                    "Show the repository list"
                                })
                                .on_click(|_, _, cx| crate::prefs::update(cx, |p| p.repo_list = !p.repo_list)),
                        )
                        .child(
                            tool_button("open", IconName::FolderOpen, "Open", None, false, cx)
                                .tooltip("Open a repository folder (Ctrl+O)")
                                .on_click(cx.listener(|this, _, _, cx| this.prompt_open(cx))),
                        )
                        .child({
                            let cloning = self.is_cloning();
                            tool_button("clone", IconName::FolderDown, "Clone", None, cloning, cx)
                                .tooltip(if cloning { "Cancel the clone" } else { "Clone a repository from a URL" })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if cloning {
                                        this.cancel_clone(cx);
                                    } else {
                                        this.open_clone_dialog(window, cx);
                                    }
                                }))
                        })
                        .child(div().w(px(10.)))
                        .children(self.remote_buttons(cx)),
                ),
            )
            .child(div().flex().items_center().gap_1().occlude().child(center).child(new_branch))
            .child(
                div().flex_1().flex().justify_end().child(
                    div().occlude().flex().items_center().gap_1().children(self.update_button(cx)).child(
                        tool_button("settings", IconName::Settings, "Settings", None, false, cx)
                            .tooltip(if cfg!(target_os = "macos") { "Settings (Cmd+,)" } else { "Settings (Ctrl+,)" })
                            .on_click(|_, _, cx| crate::settings_window::open(cx)),
                    ),
                ),
            );
        // A line under the bar sets it apart from the repository list and the sidebar below,
        // which share its colour.
        let line = cx.theme().border;
        TitleBar::new()
            .h(px(if crate::style::compact() { 38. } else { 48. }))
            .bg(bar_bg)
            .border_b_1()
            .border_color(line)
            .child(content)
    }

    /// Left of Settings, only once an update has been downloaded: restarts into it.
    fn update_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let crate::updater::State::Ready(version) = crate::updater::state() else { return None };
        Some(
            tool_button("update", IconName::CircleFadingArrowUp, "Update", None, false, cx)
                .tooltip(format!("Restart to update to {version}"))
                .on_click(cx.listener(|this, _, window, cx| this.restart_to_update(window, cx)))
                .into_any_element(),
        )
    }

    /// Restarts into the downloaded update; asks first when a fetch, pull, push or clone is
    /// running or a commit message is being written, as the restart ends or loses them.
    fn restart_to_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let running = self.net.is_some() || self.is_cloning();
        let message = !self.commit_message.read(cx).value().trim().is_empty();
        if !running && !message {
            crate::updater::restart_to_update();
            cx.notify();
            return;
        }
        let why = match (running, message) {
            (true, true) => {
                "A network operation is running and the commit message is not committed: the restart stops one and loses the other."
            }
            (true, false) => "A network operation is running: the restart stops it.",
            _ => "The commit message is not committed: the restart loses it.",
        };
        window.open_alert_dialog(cx, move |alert, _, _| {
            alert.title("Restart to update now?").description(why).show_cancel(true).ok_text("Restart").on_ok(
                |_, _, cx| {
                    crate::updater::restart_to_update();
                    cx.refresh_windows();
                    true
                },
            )
        });
    }

    /// Reads the next batch of commits off the UI thread, unless one is being read or all are.
    /// With `until`, keeps reading batches until that commit is read, then shows it.
    fn load_more(&mut self, until: Option<String>, cx: &mut Context<Self>) {
        let Some(history) = self.history() else { return };
        if history.complete || self._more.is_some() {
            return;
        }
        let pager = history.pager();
        self._more = Some(cx.spawn(async move |this, cx| {
            let batch =
                cx.background_executor().spawn(async move { History::read_more(&pager, commit_list::BATCH) }).await;
            this.update(cx, |this, cx| {
                this._more = None;
                let selected = this.history().zip(this.selected).map(|(h, ix)| h.commits[ix].id.clone());
                let Some(history) = this.state_history_mut() else { return };
                match batch {
                    Ok(batch) => {
                        history.append(batch);
                        // A batch that laid everything out again may have moved the selection.
                        if let Some(id) = selected
                            && let Some(history) = this.history().cloned()
                            && !this.reselect(&history, &id, cx)
                        {
                            this.clear_selection();
                        }
                    }
                    Err(e) => {
                        // Stop reading; what was read stays usable.
                        history.complete = true;
                        eprintln!("Cannot read more history: {e:#}");
                    }
                }
                cx.notify();
                if let Some(id) = until {
                    this.jump_to_commit(&id, cx); // reads on if still not there
                }
            })
            .ok();
        }));
    }

    /// The loaded history for appending a batch; cheap, since nothing else holds it between frames.
    fn state_history_mut(&mut self) -> Option<&mut History> {
        match &mut self.state {
            State::Loaded(h) => Some(Rc::make_mut(h)),
            _ => None,
        }
    }

    fn commit_list(&self, history: &Rc<History>, cx: &mut Context<Self>) -> impl IntoElement {
        let count = history.commits.len();
        let list = uniform_list(
            "commits",
            count,
            cx.processor(move |this, range: Range<usize>, _window, cx| {
                // Read from `this` (no copy of the history kept in the list), so a new batch can be
                // appended in place.
                let Some(history) = this.history().cloned() else { return Vec::new() };
                // Close to the end of what was read: read the next batch.
                if range.end + PREFETCH >= history.commits.len() && !history.complete {
                    this.load_more(None, cx);
                }
                let workspace = cx.entity().downgrade();
                let columns = crate::prefs::get(cx).columns;
                let can_rebase = rebasing::rebase_allowed(&history, cx);
                range
                    .filter(|&ix| ix < history.commits.len())
                    .map(|ix| {
                        let menu = MenuTarget::new(&history, ix, can_rebase, workspace.clone());
                        let merge_id = history.commits[ix].id.clone();
                        let toggle = cx.listener(move |this, _, _, cx| this.toggle_merge(merge_id.clone(), cx));
                        // The shown stash was made on this commit.
                        let stash = this.stash.as_ref().filter(|s| s.base == history.commits[ix].id).map(Stash::name);
                        commit_list::row(&history, ix, this.selected == Some(ix), stash, columns, toggle, cx)
                            .id(ix)
                            .on_click(cx.listener(move |this, e: &gpui_kit::ClickEvent, _, cx| {
                                this.copy_target = CopyTarget::Selection;
                                this.select_commit(ix, cx);
                                // A double click opens it on the whole window, as Enter does.
                                if e.click_count() == 2 {
                                    this.set_wide(true, cx);
                                }
                            }))
                            .context_menu(move |m, _, _| menu.build(m))
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.commit_scroll)
        .size_full()
        .into_any_element();
        // Clicking the history takes the keyboard back from the search box, for Up and Down.
        div()
            .size_full()
            .on_mouse_down(gpui_kit::MouseButton::Left, cx.listener(|this, _, window, cx| this.focus.focus(window, cx)))
            .flex()
            .flex_col()
            .child(
                commit_list::header(crate::prefs::get(cx).columns, cx)
                    .id("history-header")
                    .on_drag_move(cx.listener(|this, e: &DragMoveEvent<commit_list::ColumnDrag>, _, cx| {
                        let (x, right) = (f32::from(e.event.position.x), f32::from(e.bounds.right()));
                        let old = crate::prefs::get(cx).columns;
                        let columns = old.dragged(*e.drag(cx), x, right);
                        if columns != old {
                            this.columns_dirty = true;
                            crate::prefs::update_unsaved(cx, |p| p.columns = columns);
                        }
                    }))
                    .on_mouse_up(gpui_kit::MouseButton::Left, cx.listener(|this, _, _, cx| this.save_columns(cx)))
                    .on_mouse_up_out(gpui_kit::MouseButton::Left, cx.listener(|this, _, _, cx| this.save_columns(cx))),
            )
            .child(div().flex_1().min_h_0().child(with_scrollbars(list, &self.commit_scroll, false)))
    }

    /// Writes the column widths once a drag has changed them.
    fn save_columns(&mut self, cx: &App) {
        if std::mem::take(&mut self.columns_dirty) {
            crate::prefs::save_columns(cx);
        }
    }

    /// Below the history: tabs, one line about the selected commit, then its files and diff
    /// (Changes) or its whole message and metadata (Commit).
    fn details_area(&self, cx: &mut Context<Self>) -> AnyElement {
        let details = match &self.details {
            Pending::Loaded(d) => Some(d.clone()),
            _ => None,
        };
        let selected = self.shown_commit.clone();
        let theme = cx.theme();
        let (border, muted, foreground, primary) =
            (theme.border, theme.muted_foreground, theme.foreground, theme.primary);
        let tab = |id: &'static str, label: &'static str, which: DetailTab, current: DetailTab| {
            let active = which == current;
            div()
                .id(id)
                .h_full()
                .px_3()
                .flex()
                .items_center()
                .text_sm()
                .cursor_pointer()
                .border_b_2()
                .border_color(if active { primary } else { gpui_kit::transparent_black() })
                .text_color(if active { foreground } else { muted })
                .when(active, |d| d.font_weight(gpui_kit::FontWeight::SEMIBOLD))
                .child(label)
        };
        let tabs = div()
            .flex_none()
            .h(px(32.))
            .px_2()
            .flex()
            .items_end()
            .border_b_1()
            .border_color(border)
            .child(tab("tab-commit", "Commit", DetailTab::Commit, self.detail_tab).on_click(cx.listener(
                |this, _, _, cx| {
                    this.detail_tab = DetailTab::Commit;
                    cx.notify();
                },
            )))
            .child(tab("tab-changes", "Changes", DetailTab::Changes, self.detail_tab).on_click(cx.listener(
                |this, _, _, cx| {
                    this.detail_tab = DetailTab::Changes;
                    cx.notify();
                },
            )));
        // A comparison has files only: no message to show.
        let tab_now = if self.compare.is_some() { DetailTab::Changes } else { self.detail_tab };
        let body = match (tab_now, &details) {
            (DetailTab::Commit, Some(d)) => div()
                .id("commit-message")
                .size_full()
                .overflow_y_scroll()
                .child(details_pane::header(d, cx))
                .into_any_element(),
            // Loading: nothing yet, rather than a note that flashes for a moment.
            (DetailTab::Commit, None) if matches!(self.details, Pending::Loading) => div().into_any_element(),
            (DetailTab::Commit, None) => self.details_column(cx),
            (DetailTab::Changes, _) => h_resizable("details-split")
                .child(resizable_panel().size(px(340.)).child(self.details_column(cx)))
                .child(resizable_panel().child(self.diff_view(cx)))
                .into_any_element(),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .when(self.compare.is_none(), |d| d.child(tabs))
            .child(match (&self.compare, &self.stash) {
                (Some(c), _) => self.compare_line(c, cx).into_any_element(),
                (None, Some(shown)) => self.stash_line(shown, cx).into_any_element(),
                (None, None) => details_pane::summary_line(
                    selected.as_deref(),
                    self.history().is_some_and(|h| h.refs.on_github()),
                    cx,
                )
                .pr_1()
                .when(selected.is_some(), |line| line.child(self.wide_button(cx)))
                .into_any_element(),
            })
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }

    /// Above a shown stash's files: its name and message, and what can be done with it.
    fn stash_line(&self, shown: &Stash, cx: &mut Context<Self>) -> gpui_kit::Div {
        let muted = cx.theme().muted_foreground;
        let (index, message) = (shown.index, shown.message.clone());
        let button = |id: &'static str, label: &'static str, tip: &'static str| {
            Button::new(id).ghost().small().label(label).tooltip(tip)
        };
        div()
            .flex_none()
            .h(px(30.))
            .pl_3()
            .pr_1()
            .flex()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .text_sm()
            .child(div().flex_none().text_color(muted).child(IconName::Archive))
            .child(div().flex_none().font_family(crate::style::MONO).text_color(muted).child(shown.name()))
            .child(
                div().flex_1().min_w_0().truncate().font_weight(gpui_kit::FontWeight::SEMIBOLD).child(message.clone()),
            )
            .child(
                button("stash-apply", "Apply", "Put these changes back in the working tree; the stash stays")
                    .on_click(cx.listener(move |this, _, window, cx| this.apply_stash(index, false, window, cx))),
            )
            .child(
                button("stash-pop", "Pop", "Put these changes back and drop the stash")
                    .on_click(cx.listener(move |this, _, window, cx| this.apply_stash(index, true, window, cx))),
            )
            .child(button("stash-drop", "Drop…", "Delete the stash").danger().on_click(
                cx.listener(move |this, _, window, cx| this.confirm_drop_stash(index, message.clone(), window, cx)),
            ))
    }

    /// At the end of the commit's line: gives its files and diffs the whole window, or takes it back.
    fn wide_button(&self, cx: &mut Context<Self>) -> Button {
        let shortcut = if cfg!(target_os = "macos") { "Cmd+Shift+E" } else { "Ctrl+Shift+E" };
        Button::new("commit-wide")
            .ghost()
            .small()
            .icon(if self.wide { IconName::Minimize } else { IconName::Maximize })
            .tooltip(if self.wide {
                format!("Show the history, the branches and the repositories again (Esc, Left or {shortcut})")
            } else {
                format!(
                    "Give this commit's files and diffs the whole window (Enter, Right, double-click or {shortcut})"
                )
            })
            .on_click(cx.listener(|this, _, _, cx| this.toggle_wide(cx)))
    }

    /// Whether the files and diffs have the whole window: a comparison that folded the rest away,
    /// or a widened commit in the history.
    fn focused(&self) -> bool {
        match &self.compare {
            Some(c) => c.focused,
            None => self.wide && self.view == View::History && self.stash.is_none(),
        }
    }

    /// Widens the selected commit, or a comparison, or takes it back.
    pub(super) fn toggle_wide(&mut self, cx: &mut Context<Self>) {
        let wide = if self.compare.is_some() { self.focused() } else { self.wide };
        self.set_wide(!wide, cx);
    }

    /// Widens the selected commit or a comparison (`on`), or takes it back; a comparison stays
    /// open either way.
    pub(super) fn set_wide(&mut self, on: bool, cx: &mut Context<Self>) {
        if let Some(c) = &mut self.compare {
            c.focused = on;
            cx.notify();
        } else if !on {
            self.narrow(cx);
        } else if self.view == View::History && self.selected.is_some() {
            self.wide = true;
            cx.notify();
        }
    }

    /// Back from a widened commit: the history shows again, scrolled to the commit selected
    /// (the arrow keys may have moved it meanwhile).
    pub(super) fn narrow(&mut self, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.wide) {
            return;
        }
        if let Some(ix) = self.selected {
            self.commit_scroll.scroll_to_item(ix, ScrollStrategy::Center);
        }
        cx.notify();
    }

    /// Message, metadata and file list of the selected commit.
    fn details_column(&self, cx: &mut Context<Self>) -> AnyElement {
        let details = match &self.details {
            Pending::None => return details_pane::note("Select a commit", cx),
            // The label's line kept, empty, so the tree comes in below it without a jump.
            Pending::Loading => {
                return div().size_full().flex().flex_col().child(details_pane::files_label("", cx)).into_any_element();
            }
            Pending::Failed(e) => return details_pane::note(e.clone(), cx),
            Pending::Loaded(d) => d.clone(),
        };
        let files = details.clone();
        let rows = self.file_rows.clone();
        let list = uniform_list(
            "files",
            rows.len(),
            cx.processor(move |this, range: Range<usize>, _window, cx| {
                range
                    .map(|row| match &rows[row] {
                        TreeRow::Folder { path, name, depth, folded } => {
                            let path = path.clone();
                            details_pane::striped(details_pane::folder_row(name, *depth, *folded, cx), row, cx)
                                .id(row)
                                .on_click(cx.listener(move |this, _, _, cx| this.toggle_folder(path.clone(), cx)))
                                .into_any_element()
                        }
                        &TreeRow::File { index, ref name, depth } => {
                            let selected = this.selected_file == Some(index);
                            let path = files.files[index].path.clone();
                            let workspace = cx.entity().downgrade();
                            details_pane::striped(
                                details_pane::file_row(&files.files[index], name, depth, selected, cx),
                                row,
                                cx,
                            )
                            .id(row)
                            .on_click({
                                let path = path.clone();
                                cx.listener(move |this, _, window, cx| {
                                    this.set_copy_target(CopyTarget::Name(path.clone()), window, cx);
                                    this.select_file(index, cx);
                                })
                            })
                            .context_menu(move |menu, _, _| file_menu(menu, &path, &workspace))
                            .into_any_element()
                        }
                    })
                    .collect()
            }),
        )
        .size_full();
        let files_label = format!(
            "{} file{} changed{}",
            details.files.len(),
            if details.files.len() == 1 { "" } else { "s" },
            match (&self.stash, &self.compare, details.base()) {
                (_, Some(_), Some(base)) => format!(" (since they diverged at {})", &base[..base.len().min(8)]),
                (Some(shown), ..) => format!(" (made on {})", &shown.base[..shown.base.len().min(8)]),
                _ if details.parents.len() > 1 => " (against the first parent)".to_owned(),
                _ => String::new(),
            }
        );
        let list = list.track_scroll(&self.files_scroll).into_any_element();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(details_pane::files_label(files_label, cx))
            .child(div().flex_1().min_h_0().child(with_scrollbars(list, &self.files_scroll, false)))
            .into_any_element()
    }

    fn diff_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let diff = match &self.diff {
            Pending::None => {
                let empty = matches!(&self.details, Pending::Loaded(d) if d.files.is_empty());
                let note = match &self.compare {
                    _ if !empty => String::new(),
                    // Nothing on `to` since it left `from`: a pull request of it would be empty.
                    Some(c) => format!(
                        "{} has no changes since it left {}: {} already has everything on it",
                        c.to, c.from, c.from
                    ),
                    None => "This commit changes no files".to_owned(),
                };
                return details_pane::note(note, cx);
            }
            // Usually done within a frame or two: an empty pane, not a note that flashes.
            Pending::Loading => return details_pane::note("", cx),
            Pending::Failed(e) => return details_pane::note(e.clone(), cx),
            Pending::Loaded(d) => d.clone(),
        };
        let bar = self.diff_bar(&diff, true, cx);
        let body = if matches!(diff.diff, FileDiff::Empty) {
            details_pane::note(
                if self.ignore_whitespace {
                    "No changes besides whitespace (whitespace is ignored)"
                } else {
                    "No content changes (renamed or mode changed)"
                },
                cx,
            )
        } else {
            let on_number = self.line_number_click(&diff.path, cx);
            let found = self.found_in(&diff, cx).map(|hits| (self.current_hit(&hits), hits));
            diff_list("diff", diff, &self.diff_scroll, None, on_number, found, cx)
        };
        div().size_full().flex().flex_col().child(bar).child(div().flex_1().min_h_0().child(body)).into_any_element()
    }
}

/// The diff of `file` in `details` as shown, with a binary file's versions.
fn read_diff(
    repo: &Repository,
    details: &CommitDetails,
    file: &details::FileChange,
    options: diff::Options,
    dark: bool,
) -> anyhow::Result<ShownDiff> {
    let diff = diff::of(repo, details, file, options)?;
    Ok(shown::decorate_file(&file.path, diff, dark, repo, binary::commit_sides(details, file)))
}

/// A diff's lines, or a note for a binary or empty one. It scrolls both ways, and marks where
/// lines were added and removed along its right edge, under the scrollbar.
/// Buttons on a hunk's header line, given the hunk's number (0-based).
pub(crate) type HunkButtons = Rc<dyn Fn(usize, &mut App) -> AnyElement>;

fn diff_list(
    id: &'static str,
    diff: Rc<ShownDiff>,
    scroll: &UniformListScrollHandle,
    hunk_buttons: Option<HunkButtons>,
    on_number: details_pane::LineNumberClick,
    found: Option<(Option<usize>, diff_find::Hits)>,
    cx: &App,
) -> AnyElement {
    let lines = match &diff.diff {
        FileDiff::Binary => return details_pane::binary_view(diff.binary.as_ref(), cx),
        FileDiff::Empty => return details_pane::note("No content changes", cx),
        FileDiff::Text(l) => l,
    };
    let count = lines.len();
    // The list is as wide as its widest row; find the line that takes the most columns (not
    // bytes: a Japanese character is three bytes but two columns).
    let widest = lines
        .iter()
        .enumerate()
        .max_by_key(|(_, l)| match l {
            DiffLine::Hunk(t) => shown::shown_columns(t),
            DiffLine::Context { text, .. } | DiffLine::Added { text, .. } | DiffLine::Removed { text, .. } => {
                shown::shown_columns(text)
            }
            DiffLine::NoNewline => 0,
        })
        .map(|(ix, _)| ix);
    let markers = change_markers(lines, cx);
    // Per line, the number of the hunk it is in.
    let hunk_of: Rc<Vec<usize>> = Rc::new(
        lines
            .iter()
            .scan(None::<usize>, |n, l| {
                if matches!(l, DiffLine::Hunk(_)) {
                    *n = Some(n.map_or(0, |n| n + 1));
                }
                Some(n.unwrap_or(0))
            })
            .collect(),
    );
    let shown = diff.clone();
    // Per line, where the find box's text is in it, the match shown now in a stronger color.
    let found_bg = cx.theme().warning.opacity(0.3);
    let current_bg = cx.theme().warning.opacity(0.75);
    let mut found_by_line: std::collections::HashMap<usize, Vec<(Range<usize>, gpui_kit::Hsla)>> =
        std::collections::HashMap::new();
    if let Some((current, hits)) = &found {
        for (n, (line, range)) in hits.iter().enumerate() {
            let bg = if Some(n) == *current { current_bg } else { found_bg };
            found_by_line.entry(*line).or_default().push((range.clone(), bg));
        }
    }
    let found_by_line = Rc::new(found_by_line);
    // One empty row past the last line: the horizontal scrollbar lies over the list's bottom
    // edge, and would cover the last line otherwise.
    let list = uniform_list(id, count + 1, move |range: Range<usize>, _window, cx: &mut App| {
        let FileDiff::Text(lines) = &shown.diff else { return Vec::new() };
        let sides = (shown.old_side, shown.new_side);
        range
            .map(|ix| match (lines.get(ix), &hunk_buttons) {
                (None, _) => div().h(px(crate::style::row_h(details_pane::DIFF_ROW_HEIGHT))),
                (Some(DiffLine::Hunk(header)), Some(buttons)) => {
                    let buttons = buttons(hunk_of[ix], cx);
                    details_pane::hunk_row(header, buttons, cx)
                }
                (Some(line), _) => {
                    let found = found_by_line.get(&ix).map(Vec::as_slice).unwrap_or_default();
                    details_pane::diff_row(line, shown.lines.get(ix), found, sides, (id, ix), &on_number, cx)
                }
            })
            .collect()
    })
    .with_horizontal_sizing_behavior(gpui_kit::ListHorizontalSizingBehavior::Unconstrained)
    .with_width_from_item(widest)
    .track_scroll(scroll)
    .size_full()
    .into_any_element();
    div()
        .size_full()
        .relative()
        .child(list)
        .child(div().absolute().top_0().bottom_0().right_0().w(px(6.)).children(markers))
        .child(scrollbars(scroll, true))
        .into_any_element()
}

/// Ticks along the diff's right edge: one per run of added or removed lines, at its place in the
/// file, so changes far down show before scrolling there.
fn change_markers(lines: &[DiffLine], cx: &App) -> Vec<gpui_kit::Div> {
    let total = lines.len().max(1) as f32;
    let (added, removed) = (crate::style::added_fg(cx), crate::style::removed_fg(cx));
    let mut runs: Vec<(usize, usize, bool)> = Vec::new(); // start, length, added
    for (ix, line) in lines.iter().enumerate() {
        let kind = match line {
            DiffLine::Added { .. } => true,
            DiffLine::Removed { .. } => false,
            _ => continue,
        };
        match runs.last_mut() {
            Some((start, len, k)) if *k == kind && *start + *len == ix => *len += 1,
            _ => runs.push((ix, 1, kind)),
        }
    }
    runs.into_iter()
        .take(2000)
        .map(|(start, len, is_added)| {
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(gpui_kit::relative(start as f32 / total))
                .h(gpui_kit::relative(len as f32 / total))
                .min_h(px(2.))
                .bg(if is_added { added } else { removed })
        })
        .collect()
}

/// Always-visible scrollbars for a list: vertical, and horizontal with `horizontal`.
fn scrollbars(scroll: &UniformListScrollHandle, horizontal: bool) -> gpui_kit::component::scroll::Scrollbar {
    let bar =
        gpui_kit::component::scroll::Scrollbar::new(scroll).mode(gpui_kit::component::scroll::ScrollbarMode::Always);
    if horizontal {
        bar.axis(gpui_kit::component::scroll::ScrollbarAxis::Both)
    } else {
        bar.axis(gpui_kit::component::scroll::ScrollbarAxis::Vertical)
    }
}

/// `list` with its scrollbars over it.
fn with_scrollbars(list: AnyElement, scroll: &UniformListScrollHandle, horizontal: bool) -> AnyElement {
    div().size_full().relative().child(list).child(scrollbars(scroll, horizontal)).into_any_element()
}

/// `content` as a card on the frame: the main area, solid, or with the user's background colour or
/// picture showing faintly through it.
fn card(content: AnyElement, cx: &App) -> gpui_kit::Div {
    let card_border = cx.theme().border;
    let card_bg = if crate::backdrop::active(cx) {
        cx.theme().background.opacity(crate::prefs::get(cx).card_cover as f32 / 100.)
    } else {
        cx.theme().background
    };
    div().size_full().pt_2().pr_2().pb_2().child(
        div()
            .size_full()
            .rounded(px(8.))
            .border_1()
            .border_color(card_border)
            .bg(card_bg)
            .overflow_hidden()
            .child(content),
    )
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let foreground = cx.theme().foreground;
        // Over the window material the frame shows the desktop, tinted towards the theme.
        let frame = crate::chrome::frame(cx);
        let body = match &self.state {
            State::Loaded(history) if history.commits.is_empty() && history.changes.is_empty() => {
                message("This repository has no commits and no changes yet.", cx)
            }
            State::Loaded(history) => {
                let history = history.clone();
                // The sidebar marks the selected commit's refs, or the shown stash.
                let selected_id = self
                    .selected
                    .map(|ix| history.commits[ix].id.clone())
                    .or_else(|| self.stash.as_ref().map(|s| s.id.clone()));
                let (filter, filter_input) = (self.ref_filter_text.clone(), self.ref_filter.clone());
                let sidebar = sidebar::render(
                    &history,
                    self.view,
                    &self.collapsed,
                    selected_id.as_deref(),
                    &filter,
                    &filter_input,
                    cx,
                );
                let focused = self.focused();
                let main = if self.view == View::Changes {
                    self.changes_view(cx)
                } else if focused {
                    // A comparison or a widened commit: the files and diffs get the whole card.
                    self.details_area(cx)
                } else {
                    v_resizable("main-split")
                        .child(
                            resizable_panel().child(
                                div()
                                    .size_full()
                                    .flex()
                                    .flex_col()
                                    .child(self.search_bar(cx))
                                    .child(div().flex_1().min_h_0().child(self.commit_list(&history, cx))),
                            ),
                        )
                        .child(resizable_panel().size(px(480.)).child(self.details_area(cx)))
                        .into_any_element()
                };
                let main = card(main, cx).into_any_element();
                if focused {
                    main
                } else {
                    h_resizable("sidebar-split")
                        .child(resizable_panel().size(px(250.)).child(sidebar))
                        .child(resizable_panel().child(main))
                        .into_any_element()
                }
            }
            // On a card too, like the history.
            State::Empty { git_status } => {
                let welcome = self.welcome(git_status.clone(), cx);
                card(welcome, cx).pl_2().into_any_element()
            }
            State::Loading(_) => card(message("Loading history…", cx), cx).pl_2().into_any_element(),
            State::Failed(error) => card(message(error, cx), cx).pl_2().into_any_element(),
        };
        let merge = self.history().and_then(|h| h.merge.clone());
        let rebase = self.history().and_then(|h| h.rebase.clone());
        let root = div().track_focus(&self.focus).key_context(keys::CONTEXT);
        self.on_actions(root, cx)
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(frame)
            .text_color(foreground)
            // The user's colour and picture, under everything of the frame (the main card covers them).
            .children(crate::backdrop::layers(cx))
            .child(self.toolbar(cx))
            .children(self.repo_tabs(cx))
            .children(merge.map(|m| merge_banner::render(&m, cx)))
            .children(rebase.map(|r| merge_banner::render_rebase(&r, cx)))
            // Comparing branches or a widened commit folds the repository list away too.
            .child(if !crate::prefs::get(cx).repo_list || self.focused() {
                div().flex_1().min_h_0().child(body).into_any_element()
            } else {
                div()
                    .flex_1()
                    .min_h_0()
                    .child(
                        h_resizable("repos-split")
                            .child(resizable_panel().size(px(180.)).child(self.repo_column(cx)))
                            .child(resizable_panel().child(body)),
                    )
                    .into_any_element()
            })
            .children(self.status_bar(cx))
    }
}

/// A toolbar button: its icon above its label, as in the title bar of most git clients. `badge`
/// puts a count (commits to pull or push) on the icon's corner; `busy` spins in the icon's place.
fn tool_button(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    badge: Option<u32>,
    busy: bool,
    cx: &App,
) -> Button {
    let theme = cx.theme();
    // Commits waiting: the count on the pull (blue) or push (green) colour, the icon in it too.
    let tone = match id {
        "pull" => Some(crate::style::pull_color(cx)),
        "push" => Some(crate::style::push_color(cx)),
        "update" => Some(theme.primary),
        _ => None,
    };
    // The update button is there only when an update waits: always in its colour.
    let waiting = badge.is_some_and(|n| n > 0) || id == "update";
    let glyph = if busy {
        gpui_kit::component::spinner::Spinner::new().into_any_element()
    } else {
        gpui_kit::component::Icon::new(icon)
            .size(px(18.))
            .when_some(tone.filter(|_| waiting), |icon, tone| icon.text_color(tone))
            .into_any_element()
    };
    let badge = badge.filter(|n| *n > 0).map(|n| {
        let (bg, fg, border) = match tone {
            Some(tone) => (tone, gpui_kit::white(), theme.background),
            None => (theme.muted, theme.foreground, theme.border),
        };
        div()
            .absolute()
            .top(px(-6.))
            .left(px(10.))
            .h(px(16.))
            .min_w(px(17.))
            .px(px(4.))
            .rounded(px(8.))
            .bg(bg)
            .border_1()
            .border_color(border)
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(10.))
            .font_weight(gpui_kit::FontWeight::BOLD)
            .text_color(fg)
            .child(if n > 99 { "99+".to_owned() } else { n.to_string() })
    });
    let glyph = div().relative().size(px(18.)).flex().items_center().justify_center().child(glyph).children(badge);
    // Compact: the icon alone (the tooltip still names it).
    if crate::style::compact() {
        return Button::new(id).ghost().h(px(30.)).min_w(px(34.)).px_2().child(glyph);
    }
    Button::new(id).ghost().h(px(42.)).min_w(px(58.)).px_2().child(
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(3.))
            .child(glyph)
            .child(div().text_xs().line_height(px(13.)).child(if busy { "Cancel" } else { label })),
    )
}

/// A fetch, pull or push in flight.
struct NetOp {
    kind: NetKind,
    cancel: Cancel,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NetKind {
    Fetch,
    Pull,
    Push,
}

impl NetKind {
    fn label(self) -> &'static str {
        match self {
            NetKind::Fetch => "Fetch",
            NetKind::Pull => "Pull",
            NetKind::Push => "Push",
        }
    }
}

/// How an operation's outcome is reported.
enum Report {
    Done(String),
    Warning(String),
    /// No notification: the reloaded view shows the result.
    Quiet,
    /// A pull or push could not fast-forward: a dialog says why, and what may be done.
    Diverged(remote::Diverged, NetKind),
}

/// What a commit row's context menu acts on.
struct MenuTarget {
    workspace: WeakEntity<Workspace>,
    id: String,
    subject: String,
    refs: Vec<RefLabel>,
    /// The checked-out branch; `None` when HEAD is detached.
    current_branch: Option<String>,
    /// HEAD already points at this commit.
    is_head: bool,
    /// A merge or rebase is in progress: no other can start.
    merging: bool,
    /// Settings › Advanced lets the current branch be rebased.
    can_rebase: bool,
}

impl MenuTarget {
    fn new(history: &History, ix: usize, can_rebase: bool, workspace: WeakEntity<Workspace>) -> Self {
        let commit = &history.commits[ix];
        Self {
            workspace,
            id: commit.id.clone(),
            subject: commit.subject.clone(),
            refs: commit.refs.clone(),
            current_branch: history.branch.clone(),
            is_head: commit.refs.iter().any(|r| matches!(r, RefLabel::Head(_) | RefLabel::DetachedHead)),
            merging: history.merge.is_some() || history.rebase.is_some(),
            can_rebase,
        }
    }

    fn build(&self, mut menu: PopupMenu) -> PopupMenu {
        // Checkout: each branch here, each remote branch here, or the commit itself.
        for label in &self.refs {
            let (text, target) = match label {
                RefLabel::Head(_) | RefLabel::DetachedHead | RefLabel::Tag(_) => continue,
                RefLabel::Branch(b) => (format!("Checkout {b}"), CheckoutTarget::Branch(b.clone())),
                RefLabel::Remote(r) => (format!("Checkout {r}"), CheckoutTarget::Remote(r.clone())),
            };
            menu = menu.item(self.item(text, move |this, window, cx| this.checkout(target.clone(), window, cx)));
        }
        let id = self.id.clone();
        menu = menu.item(
            self.item("Checkout this commit (detached HEAD)", move |this, window, cx| {
                this.checkout(CheckoutTarget::Detached(id.clone()), window, cx)
            })
            .disabled(self.is_head && self.current_branch.is_none()),
        );

        let id = self.id.clone();
        menu =
            menu.item(self.item("Create branch here…", move |this, window, cx| {
                this.open_new_branch(Some(id.clone()), window, cx)
            }));
        let id = self.id.clone();
        menu = menu.item(self.item("Create tag here…", move |this, window, cx| this.new_tag(id.clone(), window, cx)));

        // Merge this commit's branches (or the commit itself) into the current branch.
        if let Some(current) = &self.current_branch
            && !self.is_head
        {
            menu = menu.separator().label(format!("Merge into '{current}'"));
            let mut sources: Vec<(String, String)> = self
                .refs
                .iter()
                .filter_map(|r| match r {
                    RefLabel::Branch(b) | RefLabel::Remote(b) => Some((b.clone(), b.clone())),
                    _ => None,
                })
                .collect();
            if sources.is_empty() {
                sources.push((self.id.clone(), format!("commit {}", &self.id[..self.id.len().min(8)])));
            }
            for (rev, name) in sources {
                for no_ff in [false, true] {
                    let text = if no_ff {
                        format!("Merge {name} (always create a merge commit)")
                    } else {
                        format!("Merge {name}")
                    };
                    let (rev, name) = (rev.clone(), name.clone());
                    menu = menu.item(
                        self.item(text, move |this, window, cx| {
                            this.merge(rev.clone(), name.clone(), no_ff, window, cx)
                        })
                        .disabled(self.merging),
                    );
                }
            }
        }

        // Rebase the current branch onto this commit (or its branch).
        if let Some(current) = &self.current_branch
            && !self.is_head
            && self.can_rebase
        {
            let (rev, name) = self
                .refs
                .iter()
                .find_map(|r| match r {
                    RefLabel::Branch(b) | RefLabel::Remote(b) => Some((b.clone(), b.clone())),
                    _ => None,
                })
                .unwrap_or_else(|| (self.id.clone(), format!("commit {}", &self.id[..self.id.len().min(8)])));
            menu = menu.item(
                self.item(format!("Rebase '{current}' onto {name}…"), move |this, window, cx| {
                    this.rebase(rev.clone(), name.clone(), window, cx)
                })
                .disabled(self.merging),
            );
        }

        // Reset the current branch (or detached HEAD) to this commit.
        let what = self.current_branch.as_deref().map_or_else(|| "HEAD".to_owned(), |b| format!("'{b}'"));
        menu = menu.separator().label(format!("Reset {what} to here"));
        for (text, mode) in
            [("Soft: keep changes staged", ResetMode::Soft), ("Mixed: keep changes unstaged", ResetMode::Mixed)]
        {
            let id = self.id.clone();
            menu = menu.item(
                self.item(text, move |this, window, cx| this.reset(id.clone(), mode, window, cx))
                    .disabled(self.is_head),
            );
        }
        let id = self.id.clone();
        menu = menu.item(
            self.item("Hard: discard changes…", move |this, window, cx| {
                this.confirm_hard_reset(id.clone(), window, cx)
            })
            .danger(),
        );

        let (id, subject) = (self.id.clone(), self.subject.clone());
        menu.separator()
            .item(self.item("Copy commit id", move |this, window, cx| this.copy(id.clone(), window, cx)))
            .item(self.item("Copy subject", move |this, window, cx| this.copy(subject.clone(), window, cx)))
    }

    /// A menu item that runs `action` on the workspace.
    fn item(
        &self,
        label: impl Into<SharedString>,
        action: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
    ) -> PopupMenuItem {
        let workspace = self.workspace.clone();
        PopupMenuItem::new(label).on_click(move |_, window, cx| {
            workspace.update(cx, |this, cx| action(this, window, cx)).ok();
        })
    }
}

/// What is checked out: the branch, the branch being rebased, or a detached HEAD.
fn head_label(history: &History) -> String {
    match (&history.branch, history.rebase.as_ref().and_then(|r| r.branch.as_ref())) {
        (Some(branch), _) => branch.clone(),
        (None, Some(rebasing)) => format!("{rebasing} (rebasing)"),
        (None, None) => "detached HEAD".to_owned(),
    }
}

/// The right-click menu of a file in a commit or in the local changes.
pub(crate) fn file_menu(menu: PopupMenu, path: &str, workspace: &WeakEntity<Workspace>) -> PopupMenu {
    let (history_of, copy, copy_full, open) = (path.to_owned(), path.to_owned(), path.to_owned(), path.to_owned());
    let (w1, w2, w3, w4) = (workspace.clone(), workspace.clone(), workspace.clone(), workspace.clone());
    menu.item(PopupMenuItem::new("Show file history").on_click(move |_, window, cx| {
        let path = history_of.clone();
        w1.update(cx, |this, cx| this.show_file_history(path, window, cx)).ok();
    }))
    .item(PopupMenuItem::new("Open file").on_click(move |_, window, cx| {
        w3.update(cx, |this, cx| this.open_file(&open, window, cx)).ok();
    }))
    .separator()
    .item(PopupMenuItem::new("Copy path").on_click(move |_, window, cx| {
        w4.update(cx, |this, cx| this.copy_full_path(&copy_full, window, cx)).ok();
    }))
    .item(PopupMenuItem::new("Copy relative path").on_click(move |_, window, cx| {
        let path = copy.clone();
        w2.update(cx, |this, cx| this.copy(path, window, cx)).ok();
    }))
}

fn style_warning(cx: &App) -> gpui_kit::Hsla {
    crate::style::modified_fg(cx)
}

/// 1234567 → "1,234,567".
fn group_digits(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn message(text: &str, cx: &App) -> AnyElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_1()
        .text_color(cx.theme().muted_foreground)
        .children(text.lines().map(|l| div().child(l.to_owned())))
        .into_any_element()
}

fn git_status() -> String {
    match himeko_core::git::version() {
        Ok((major, minor, patch)) if (major, minor) >= himeko_core::git::MINIMUM_VERSION => {
            format!("git {major}.{minor}.{patch}")
        }
        Ok((major, minor, patch)) => {
            let (min_major, min_minor) = himeko_core::git::MINIMUM_VERSION;
            format!("git {major}.{minor}.{patch} is too old: HimekoGit needs {min_major}.{min_minor} or newer")
        }
        Err(e) => format!("{e:#}"),
    }
}

/// The sidebar's foldable groups below the sections: each remote, and every folder of the local
/// and remote branches.
fn group_keys(refs: &himeko_core::refs::Refs) -> Vec<String> {
    let mut keys: Vec<String> =
        refs.branches.iter().flat_map(|b| sidebar::folder_keys(sidebar::BRANCHES, &b.name)).collect();
    for (remote, branches) in &refs.remotes {
        let section = sidebar::remote_key(remote);
        keys.extend(branches.iter().flat_map(|rb| sidebar::folder_keys(&section, &rb.branch)));
        keys.push(section);
    }
    keys
}

/// The sidebar groups to keep open around the current branch: the folders down to it. Remotes
/// stay folded: opening one shows all its branches, and the current branch already shows how it
/// stands against its upstream.
fn way_to_current(refs: &himeko_core::refs::Refs) -> HashSet<String> {
    (refs.branches.iter().filter(|b| b.is_head))
        .flat_map(|b| sidebar::folder_keys(sidebar::BRANCHES, &b.name))
        .collect()
}

#[cfg(test)]
mod fold_tests {
    use super::*;
    use himeko_core::refs::{Branch, Refs, RemoteBranch};

    #[test]
    fn keeps_the_way_to_the_current_branch_open() {
        let branch = |name: &str, head: bool| Branch {
            name: name.into(),
            target: String::new(),
            is_head: head,
            upstream: Some(format!("origin/{name}")),
            ahead: 0,
            behind: 0,
            upstream_gone: false,
            worktree: None,
        };
        let remote = |branch: &str| RemoteBranch {
            name: format!("origin/{branch}"),
            branch: branch.into(),
            target: String::new(),
        };
        let mut refs = Refs { default_branch: Some("main".into()), ..Refs::default() };
        refs.branches = vec![branch("main", false), branch("feature/login/form", true), branch("fix/crash", false)];
        refs.remotes.insert(
            "origin".into(),
            vec![remote("main"), remote("feature/login/form"), remote("fix/crash"), remote("release/1.0")],
        );
        refs.remotes.insert("upstream".into(), vec![]);
        let open = way_to_current(&refs);
        let mut open: Vec<_> = open.into_iter().collect();
        open.sort();
        assert_eq!(open, ["branches/feature/", "branches/feature/login/"]);
        // Everything else folds: fix/, release/ and the remotes.
        let all = group_keys(&refs);
        assert!(all.contains(&"branches/fix/".to_owned()) && all.contains(&"remote:upstream".to_owned()));
    }
}

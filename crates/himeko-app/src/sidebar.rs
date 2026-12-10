//! Left of the history: local branches, remote branches by remote, and tags.
//! Click a ref to show its commit; double-click a branch to check it out; right-click for more.

use std::collections::HashSet;
use std::path::PathBuf;

use gpui_kit::Entity;
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, ClickEvent, Context, FontWeight, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled, WeakEntity, Window, div, px,
};
use himeko_core::ops::CheckoutTarget;

use crate::commit_list::History;
use crate::style;
use crate::workspace::{CopyTarget, View, Workspace};

const ROW_HEIGHT: f32 = 24.;

/// Lucide's check with a thicker stroke (3 instead of 2).
const BOLD_CHECK: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"><path d="M20 6 9 17l-5-5"/></svg>"#;

/// Section keys for the collapsed set.
pub const BRANCHES: &str = "branches";
pub const REMOTES: &str = "remotes";
pub const TAGS: &str = "tags";
pub const STASHES: &str = "stashes";
pub const SUBMODULES: &str = "submodules";
pub const WORKTREES: &str = "worktrees";

pub fn remote_key(remote: &str) -> String {
    format!("remote:{remote}")
}

/// Sections collapsed when a repository is first shown: tags can be many.
pub fn default_collapsed() -> HashSet<String> {
    HashSet::from([TAGS.to_owned()])
}

/// What a sidebar row stands for.
#[derive(Clone)]
enum Entry {
    /// `worktree`: the folder of the other working tree it is checked out in.
    Branch {
        name: String,
        is_head: bool,
        worktree: Option<PathBuf>,
    },
    Remote {
        name: String,
    },
    Tag {
        name: String,
    },
    Stash {
        index: usize,
        message: String,
    },
}

fn refs_changes_count(history: &History) -> usize {
    history.changes.file_count()
}

/// The icon beside a ref of this kind.
fn entry_icon(entry: &Entry) -> IconName {
    match entry {
        Entry::Branch { worktree: Some(_), .. } => IconName::FolderGit2,
        Entry::Branch { .. } | Entry::Remote { .. } => IconName::GitBranch,
        Entry::Tag { .. } => IconName::Tag,
        Entry::Stash { .. } => IconName::Archive,
    }
}

/// Case-insensitive match of a ref name against the filter text (already lowercase).
fn matches(name: &str, filter: &str) -> bool {
    filter.is_empty() || name.to_lowercase().contains(filter)
}

/// The sidebar: the filter box above the ref list. While `filter` (any case) is not empty, only
/// matching refs are listed, every section and folder is open, and a remote without a match is
/// left out.
pub fn render(
    history: &History,
    view: View,
    collapsed: &HashSet<String>,
    selected_commit: Option<&str>,
    filter: &str,
    filter_input: &Entity<InputState>,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let theme = cx.theme();
    let (muted, active, sidebar_bg, border) = (theme.muted_foreground, theme.list_active, theme.sidebar, theme.border);
    let (hover, primary) = (theme.list_hover, theme.primary);
    let workspace = cx.entity().downgrade();
    let current = history.branch.clone().unwrap_or_default();
    let refs = &history.refs;
    let filter = filter.trim().to_lowercase();
    let filtering = !filter.is_empty();
    let all_open = HashSet::new();
    let collapsed = if filtering { &all_open } else { collapsed };
    let mut rows: Vec<AnyElement> = Vec::new();

    // The repository's name, then the two views of the main area.
    if !filtering {
        rows.push(
            div()
                .h(px(crate::style::row_h(ROW_HEIGHT + 4.)))
                .px_3()
                .flex()
                .items_center()
                .text_base()
                .font_weight(FontWeight::BOLD)
                .child(div().truncate().child(history.repo.name()))
                .into_any_element(),
        );
        let changed = refs_changes_count(history);
        for (target, label, count, icon) in [
            (View::Changes, "Local Changes", changed, IconName::FilePenLine),
            (View::History, "All Commits", 0, IconName::GitCommitHorizontal),
        ] {
            rows.push(
                div()
                    .id(label)
                    .h(px(crate::style::row_h(ROW_HEIGHT + 4.)))
                    .mx_1()
                    .px_2()
                    .rounded(px(style::ROW_RADIUS))
                    .flex()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .when_bg(view == target, active)
                    .when(view != target, |d| d.hover(|s| s.bg(hover)))
                    .when_bold(view == target)
                    .child(Icon::new(icon).size(px(15.)).text_color(if view == target { primary } else { muted }))
                    .child(div().flex_1().child(label))
                    .children((count > 0).then(|| div().text_xs().text_color(muted).child(count.to_string())))
                    .on_click(cx.listener(move |this, _, _, cx| this.set_view(target, cx)))
                    .into_any_element(),
            );
        }
        rows.push(div().h(px(6.)).into_any_element());
    }

    let branches: Vec<_> = refs.branches.iter().filter(|b| matches(&b.name, &filter)).collect();
    let remotes: Vec<(&String, Vec<_>)> = refs
        .remotes
        .iter()
        .map(|(remote, list)| (remote, list.iter().filter(|rb| matches(&rb.name, &filter)).collect::<Vec<_>>()))
        .filter(|(_, list)| !filtering || !list.is_empty())
        .collect();
    // Tags and stashes can be turned off in Settings.
    let prefs = crate::prefs::get(cx);
    let tags: Vec<_> = refs.tags.iter().filter(|t| prefs.show_tags && matches(&t.name, &filter)).collect();
    let stashes: Vec<_> = refs.stashes.iter().filter(|s| prefs.show_stashes && matches(&s.message, &filter)).collect();

    // The other working trees; a click opens one as a repository.
    let worktrees: Vec<_> = refs
        .worktrees
        .iter()
        .filter(|w| matches(&w.name(), &filter) || w.branch.as_deref().is_some_and(|b| matches(b, &filter)))
        .collect();
    if !worktrees.is_empty() {
        rows.push(header(WORKTREES, "Worktrees", collapsed, muted, cx));
    }
    if !collapsed.contains(WORKTREES) {
        for wt in &worktrees {
            rows.push(worktree_row(wt, muted, cx));
        }
    }

    // Branches, as a tree of `/`-separated folders.
    rows.push(header(BRANCHES, "Branches", collapsed, muted, cx));
    if !collapsed.contains(BRANCHES) {
        let spec = |b: &himeko_core::refs::Branch| RowSpec {
            id: format!("b-{}", b.name),
            indent: 1,
            label: b.name.clone(),
            marker: if b.is_head { "✓" } else { "" },
            bold: b.is_head,
            trailing: String::new(),
            sync: (b.ahead, b.behind),
            gone: b.upstream_gone.then(|| b.upstream.clone().unwrap_or_default()),
            target: b.target.clone(),
            entry: Entry::Branch { name: b.name.clone(), is_head: b.is_head, worktree: b.worktree.clone() },
        };
        // The default branch first, by its whole name, out of the folder tree.
        let default = refs.default_branch.as_deref();
        if let Some(b) = branches.iter().find(|b| Some(b.name.as_str()) == default) {
            rows.push(ref_row(spec(b), selected_commit, active, muted, &current, workspace.clone(), cx));
        }
        let specs = branches.iter().filter(|b| Some(b.name.as_str()) != default).map(|b| spec(b));
        let ctx = RowCtx { selected_commit, active, muted, current: &current, workspace: &workspace };
        push_tree(&mut rows, BRANCHES, specs.collect(), collapsed, &ctx, cx);
    }

    // Remotes, each collapsible on its own, with folders like branches.
    rows.push(header(REMOTES, "Remotes", collapsed, muted, cx));
    if !collapsed.contains(REMOTES) {
        for (remote, branches) in &remotes {
            let key = remote_key(remote);
            let url = history.refs.remote_urls.get(*remote).cloned();
            rows.push(sub_header(&key, remote, SubKind::Remote(url), 1, collapsed, muted, cx));
            if collapsed.contains(&key) {
                continue;
            }
            let specs = branches.iter().map(|rb| RowSpec {
                id: format!("r-{}", rb.name),
                indent: 2,
                label: rb.branch.clone(),
                marker: "",
                bold: false,
                trailing: String::new(),
                sync: (0, 0),
                gone: None,
                target: rb.target.clone(),
                entry: Entry::Remote { name: rb.name.clone() },
            });
            let ctx = RowCtx { selected_commit, active, muted, current: &current, workspace: &workspace };
            push_tree(&mut rows, &key, specs.collect(), collapsed, &ctx, cx);
        }
    }

    // Tags
    if prefs.show_tags && (!filtering || !tags.is_empty()) {
        rows.push(header(TAGS, "Tags", collapsed, muted, cx));
    }
    if !collapsed.contains(TAGS) {
        for t in &tags {
            rows.push(ref_row(
                RowSpec {
                    id: format!("t-{}", t.name),
                    indent: 1,
                    label: t.name.clone(),
                    marker: "",
                    bold: false,
                    trailing: String::new(),
                    sync: (0, 0),
                    gone: None,
                    target: t.target.clone(),
                    entry: Entry::Tag { name: t.name.clone() },
                },
                selected_commit,
                active,
                muted,
                &current,
                workspace.clone(),
                cx,
            ));
        }
    }

    // Stashes; a click shows the commit each was made on.
    if prefs.show_stashes && (!filtering || !stashes.is_empty()) {
        rows.push(header(STASHES, "Stashes", collapsed, muted, cx));
    }
    if !collapsed.contains(STASHES) {
        for st in &stashes {
            rows.push(ref_row(
                RowSpec {
                    id: format!("s-{}", st.index),
                    indent: 1,
                    label: st.message.clone(),
                    marker: "",
                    bold: false,
                    trailing: st.name(),
                    sync: (0, 0),
                    gone: None,
                    // The stash itself: marked while it is shown.
                    target: st.id.clone(),
                    entry: Entry::Stash { index: st.index, message: st.message.clone() },
                },
                selected_commit,
                active,
                muted,
                &current,
                workspace.clone(),
                cx,
            ));
        }
    }

    // Submodules; a click opens one (once it is checked out) as a repository.
    let submodules: Vec<_> = refs.submodules.iter().filter(|s| matches(&s.path, &filter)).collect();
    if !submodules.is_empty() {
        rows.push(header(SUBMODULES, "Submodules", collapsed, muted, cx));
    }
    if !collapsed.contains(SUBMODULES) {
        for sub in &submodules {
            let path = history.repo.root.join(&sub.path);
            let state = if !sub.initialized {
                "not checked out"
            } else if sub.conflicted {
                "conflict"
            } else if sub.modified {
                "moved"
            } else {
                ""
            };
            let open = sub.initialized;
            rows.push(
                div()
                    .id(SharedString::from(format!("m-{}", sub.path)))
                    .h(px(crate::style::row_h(ROW_HEIGHT)))
                    .mx_1()
                    .rounded(px(style::ROW_RADIUS))
                    .when(open, |d| d.hover(|s| s.bg(hover)))
                    .pl(px(8. + 14.))
                    .pr_2()
                    .flex()
                    .items_center()
                    .gap_1()
                    .when(open, |d| d.cursor_pointer())
                    .when(!open, |d| d.text_color(muted))
                    .child(div().w(px(12.)).flex_none())
                    .child(row_icon(IconName::Boxes, muted))
                    .child(div().flex_1().min_w_0().truncate().child(sub.path.clone()))
                    .child(div().flex_none().text_xs().text_color(muted).child(state))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if open {
                            this.open_path(path.clone(), cx);
                        }
                    }))
                    .into_any_element(),
            );
        }
    }

    let nothing = filtering
        && worktrees.is_empty()
        && branches.is_empty()
        && remotes.is_empty()
        && tags.is_empty()
        && stashes.is_empty()
        && submodules.is_empty();
    let list = div()
        .id("sidebar-refs")
        .flex_1()
        .min_h_0()
        .py_1()
        .overflow_y_scroll()
        .text_sm()
        .children(rows)
        .children(nothing.then(|| div().px_3().py_2().text_color(muted).child("No branch, remote or tag matches")));

    let _ = (sidebar_bg, border); // the frame's color shows through
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(div().flex_none().p_2().child(Input::new(filter_input).small().cleanable(true)))
        .child(list)
        .into_any_element()
}

/// A section title; click folds it.
fn header(
    key: &'static str,
    title: &'static str,
    collapsed: &HashSet<String>,
    muted: Hsla,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let folded = collapsed.contains(key);
    let hover = cx.theme().list_hover;
    let workspace = cx.entity().downgrade();
    let row = div()
        .id(key)
        .h(px(crate::style::row_h(ROW_HEIGHT + 4.)))
        .mx_1()
        .px_2()
        .mt_1()
        .rounded(px(style::ROW_RADIUS))
        .flex()
        .items_center()
        .gap_1p5()
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover(|s| s.bg(hover))
        .child(chevron(folded, muted))
        .child(div().flex_1().child(title))
        .on_click(cx.listener(move |this, _, _, cx| this.toggle_section(key.to_owned(), cx)));
    if key == REMOTES {
        return row
            .context_menu(move |menu, _, _| {
                let workspace = workspace.clone();
                menu.item(PopupMenuItem::new("Add remote…").on_click(move |_, window, cx| {
                    workspace.update(cx, |this, cx| this.add_remote(window, cx)).ok();
                }))
            })
            .into_any_element();
    }
    if key != BRANCHES {
        return row.into_any_element();
    }
    row.context_menu(move |menu, _, cx| {
        let (folder, workspace, gone) =
            (workspace.clone(), workspace.clone(), workspace.upgrade().is_some_and(|w| w.read(cx).has_gone_branches()));
        menu.item(PopupMenuItem::new("Fold all but the current branch").on_click(move |_, _, cx| {
            folder.update(cx, |this, cx| this.fold_to_current(cx)).ok();
        }))
        .separator()
        .item(PopupMenuItem::new("Clean up gone branches…").disabled(!gone).on_click(
            move |_, window, cx| {
                workspace.update(cx, |this, cx| this.clean_gone_branches(window, cx)).ok();
            },
        ))
    })
    .into_any_element()
}

/// What every ref row needs besides its own spec.
struct RowCtx<'a> {
    selected_commit: Option<&'a str>,
    active: Hsla,
    muted: Hsla,
    current: &'a str,
    workspace: &'a WeakEntity<Workspace>,
}

/// Rows for refs named like paths (`feature/login/form`): a foldable row per folder, the ref
/// itself under it by its last part. `specs` must be sorted by name, as git lists them, which
/// keeps each folder's refs together. Folder keys are `<section>/<folder path>/`.
fn push_tree(
    rows: &mut Vec<AnyElement>,
    section: &str,
    specs: Vec<RowSpec>,
    collapsed: &HashSet<String>,
    ctx: &RowCtx,
    cx: &mut Context<Workspace>,
) {
    let mut open: Vec<String> = Vec::new(); // folders entered so far, outermost first
    for mut spec in specs {
        let parts: Vec<String> = spec.label.split('/').map(str::to_owned).collect();
        let folders = &parts[..parts.len() - 1];
        // Leave folders this ref is not in, enter the ones it is in.
        let common = open.iter().zip(folders).take_while(|(a, b)| a == b).count();
        open.truncate(common);
        let base = spec.indent;
        for (depth, name) in folders.iter().enumerate().skip(common) {
            open.push(name.clone());
            let path = open.join("/");
            // A folder inside a folded one is not shown either.
            if !hidden_by(section, &open[..depth], collapsed) {
                let key = format!("{section}/{path}/");
                rows.push(sub_header(&key, name, SubKind::Folder, base + depth, collapsed, ctx.muted, cx));
            }
        }
        if hidden_by(section, folders, collapsed) {
            continue;
        }
        spec.indent = base + folders.len();
        spec.label = parts.last().cloned().unwrap_or_default();
        rows.push(ref_row(spec, ctx.selected_commit, ctx.active, ctx.muted, ctx.current, ctx.workspace.clone(), cx));
    }
}

/// The collapsed-set keys of the folders enclosing the ref `name` in `section`, outermost first:
/// `feature/login/form` is in `<section>/feature/` and `<section>/feature/login/`.
pub fn folder_keys(section: &str, name: &str) -> Vec<String> {
    let parts: Vec<&str> = name.split('/').collect();
    (1..parts.len()).map(|depth| format!("{section}/{}/", parts[..depth].join("/"))).collect()
}

/// Whether one of `folders` (or an enclosing one) is folded.
fn hidden_by(section: &str, folders: &[String], collapsed: &HashSet<String>) -> bool {
    (1..=folders.len()).any(|depth| collapsed.contains(&format!("{section}/{}/", folders[..depth].join("/"))))
}

/// What a foldable row under a section stands for: a remote (with its URL), or a folder of refs.
#[derive(Clone, PartialEq, Eq)]
enum SubKind {
    Remote(Option<String>),
    Folder,
}

/// The fold chevron, in its own column so icons and names line up.
fn chevron(folded: bool, muted: Hsla) -> gpui_kit::Div {
    div()
        .w(px(12.))
        .flex_none()
        .flex()
        .justify_center()
        .text_color(muted)
        .child(Icon::new(if folded { IconName::ChevronRight } else { IconName::ChevronDown }).size(px(12.)))
}

/// The icon column of a row.
fn row_icon(icon: IconName, color: Hsla) -> gpui_kit::Div {
    div().w(px(16.)).flex_none().flex().justify_center().text_color(color).child(Icon::new(icon).size(px(14.)))
}

/// A foldable row: a remote's name under Remotes, or a folder of refs. No count of what is in
/// it: the numbers at the right edge are the branches' commits to push and pull.
fn sub_header(
    key: &str,
    label: &str,
    kind: SubKind,
    indent: usize,
    collapsed: &HashSet<String>,
    muted: Hsla,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let folded = collapsed.contains(key);
    let key_owned = key.to_owned();
    let remote = label;
    let hover = cx.theme().list_hover;
    let row = div()
        .id(SharedString::from(key.to_owned()))
        .h(px(crate::style::row_h(ROW_HEIGHT)))
        .mx_1()
        .rounded(px(style::ROW_RADIUS))
        .hover(|s| s.bg(hover))
        .pl(px(8. + 14. * indent as f32))
        .pr_2()
        .flex()
        .items_center()
        .gap_1()
        .cursor_pointer()
        .child(chevron(folded, muted))
        .child(row_icon(
            match &kind {
                SubKind::Remote(_) => IconName::Cloud,
                SubKind::Folder if folded => IconName::Folder,
                SubKind::Folder => IconName::FolderOpen,
            },
            muted,
        ))
        .child(div().flex_1().truncate().child(remote.to_owned()))
        .on_click(cx.listener(move |this, _, _, cx| this.toggle_section(key_owned.clone(), cx)));
    let SubKind::Remote(url) = kind else { return row.into_any_element() };
    // Where it points, and what can be done with it.
    let shown = url.as_deref().map(himeko_core::remotes::shown_url);
    let name = remote.to_owned();
    let workspace = cx.entity().downgrade();
    // (its URL heads the menu: a tooltip would cover the menu's first lines)
    row.context_menu(move |menu, _, _| {
        let action = |label: &str, run: fn(&mut Workspace, String, &mut gpui_kit::Window, &mut Context<Workspace>)| {
            let (workspace, name) = (workspace.clone(), name.clone());
            PopupMenuItem::new(label.to_owned()).on_click(move |_, window, cx| {
                workspace.update(cx, |this, cx| run(this, name.clone(), window, cx)).ok();
            })
        };
        menu.label(shown.clone().unwrap_or_else(|| "No URL".into()))
            .item(action("Copy URL", Workspace::copy_remote_url).disabled(shown.is_none()))
            .separator()
            .item(action("Edit…", Workspace::edit_remote))
            .item(action("Remove…", Workspace::remove_remote).danger())
            .separator()
            .item({
                let workspace = workspace.clone();
                PopupMenuItem::new("Add remote…").on_click(move |_, window, cx| {
                    workspace.update(cx, |this, cx| this.add_remote(window, cx)).ok();
                })
            })
    })
    .into_any_element()
}

/// Another working tree: its folder's name, then its branch (or that it is detached, missing or
/// locked). A click opens it; its menu shows it in the file manager, copies its path or deletes
/// it (not a locked one: unlocking is left to the command line).
fn worktree_row(wt: &himeko_core::worktrees::Worktree, muted: Hsla, cx: &mut Context<Workspace>) -> AnyElement {
    let hover = cx.theme().list_hover;
    let state = if wt.missing {
        "missing".to_owned()
    } else if wt.locked {
        "locked".to_owned()
    } else {
        wt.branch.clone().unwrap_or_else(|| "detached".into())
    };
    let can_open = !wt.missing;
    let (path, name) = (wt.path.clone(), wt.name());
    let tip = path.display().to_string();
    let workspace = cx.entity().downgrade();
    let worktree = wt.clone();
    div()
        .id(SharedString::from(format!("w-{}", path.display())))
        .h(px(crate::style::row_h(ROW_HEIGHT)))
        .mx_1()
        .rounded(px(style::ROW_RADIUS))
        .hover(|s| s.bg(hover))
        .pl(px(8. + 14.))
        .pr_2()
        .flex()
        .items_center()
        .gap_1()
        .when(can_open, |d| d.cursor_pointer())
        .when(!can_open, |d| d.text_color(muted))
        .child(div().w(px(12.)).flex_none())
        .child(row_icon(IconName::FolderGit2, muted))
        .child(div().flex_1().min_w_0().truncate().child(name.clone()))
        .child(div().flex_none().max_w(px(140.)).truncate().text_xs().text_color(muted).child(state))
        .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx))
        .on_click({
            let path = path.clone();
            cx.listener(move |this, _, _, cx| {
                if can_open {
                    this.open_path(path.clone(), cx);
                }
            })
        })
        .context_menu(move |menu, _, _| {
            let (opener, copier, deleter) = (workspace.clone(), workspace.clone(), workspace.clone());
            let (open, reveal, copied, delete) =
                (path.clone(), path.clone(), path.display().to_string(), worktree.clone());
            menu.item(PopupMenuItem::new(format!("Open {name}")).disabled(!can_open).on_click(move |_, _, cx| {
                opener.update(cx, |this, cx| this.open_path(open.clone(), cx)).ok();
            }))
            .item(
                PopupMenuItem::new(if cfg!(target_os = "macos") {
                    "Show in Finder"
                } else if cfg!(windows) {
                    "Show in Explorer"
                } else {
                    "Show in folder"
                })
                .disabled(!can_open)
                .on_click(move |_, _, cx| cx.reveal_path(&reveal)),
            )
            .item(PopupMenuItem::new("Copy path").on_click(move |_, window, cx| {
                copier.update(cx, |this, cx| this.copy(copied.clone(), window, cx)).ok();
            }))
            .separator()
            .item(
                PopupMenuItem::new(format!("Delete {name}…")).disabled(worktree.locked).danger().on_click(
                    move |_, window, cx| {
                        deleter.update(cx, |this, cx| this.delete_worktree(delete.clone(), window, cx)).ok();
                    },
                ),
            )
        })
        .into_any_element()
}

struct RowSpec {
    id: String,
    indent: usize,
    label: String,
    marker: &'static str,
    bold: bool,
    trailing: String,
    /// Commits to push and to pull, shown as coloured pills.
    sync: (u32, u32),
    /// The upstream (e.g. `origin/x`) when it no longer exists on the remote.
    gone: Option<String>,
    target: String,
    entry: Entry,
}

#[allow(clippy::too_many_arguments)]
fn ref_row(
    spec: RowSpec,
    selected_commit: Option<&str>,
    active: Hsla,
    muted: Hsla,
    current: &str,
    workspace: WeakEntity<Workspace>,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let selected = selected_commit == Some(spec.target.as_str());
    let target = spec.target.clone();
    let entry = spec.entry.clone();
    let menu_entry = spec.entry.clone();
    let current = current.to_owned();
    let (hover, warning, foreground) = (cx.theme().list_hover, cx.theme().warning, cx.theme().foreground);
    let gone_tip = spec.gone.clone().map(|up| format!("Its upstream {up} no longer exists on the remote"));
    let worktree_tip = match &spec.entry {
        Entry::Branch { worktree: Some(path), .. } => Some(format!("Checked out in the worktree {}", path.display())),
        _ => None,
    };
    let tip = Some([gone_tip, worktree_tip].into_iter().flatten().collect::<Vec<_>>().join(
        "
",
    ))
    .filter(|t| !t.is_empty());
    let row = div()
        .id(SharedString::from(spec.id))
        .h(px(crate::style::row_h(ROW_HEIGHT)))
        .mx_1()
        .rounded(px(style::ROW_RADIUS))
        .when(!selected, |d| d.hover(|s| s.bg(hover)))
        .pl(px(8. + 14. * spec.indent as f32))
        .pr_2()
        .flex()
        .items_center()
        .gap_1()
        .cursor_pointer()
        .when_bg(selected, active)
        .child(div().w(px(12.)).flex_none())
        .child(
            if spec.marker.is_empty() {
                row_icon(entry_icon(&spec.entry), muted)
            } else {
                // The checked-out branch: a heavier check than the icon set's, to match its bold name.
                div()
                    .w(px(16.))
                    .flex_none()
                    .flex()
                    .justify_center()
                    .text_color(style::added_fg(cx))
                    .child(Icon::default().data(BOLD_CHECK).size(px(15.)))
            }
            .relative()
            // A gone upstream: a warning badge over the icon's lower right corner, inside the icon's
            // column so it does not crowd the name.
            .when(spec.gone.is_some(), |d| {
                d.child(
                    div()
                        .absolute()
                        .right(px(0.))
                        .bottom(px(-2.))
                        .text_color(warning)
                        .child(Icon::new(IconName::TriangleAlert).size(px(9.))),
                )
            }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                // The checked-out branch: bold in full color, a step above the semibold of
                // selected views and section titles.
                .when(spec.bold, |d| d.font_weight(FontWeight::BOLD).text_color(foreground))
                .child(spec.label),
        )
        .child(div().flex_none().text_xs().text_color(muted).child(spec.trailing))
        .when(spec.sync.0 > 0, |d| d.child(style::sync_pill("↑", spec.sync.0, style::push_color(cx))))
        .when(spec.sync.1 > 0, |d| d.child(style::sync_pill("↓", spec.sync.1, style::pull_color(cx))))
        .when_some(tip, |d, tip| {
            d.tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx))
        })
        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            let name = match &entry {
                Entry::Branch { name, .. } | Entry::Remote { name } | Entry::Tag { name } => name.clone(),
                Entry::Stash { index, .. } => format!("stash@{{{index}}}"),
            };
            this.set_copy_target(CopyTarget::Name(name), window, cx);
            // A stash is shown below the history (it is not in it); a ref selects its commit.
            if let Entry::Stash { index, .. } = &entry {
                this.show_stash(*index, cx);
                return;
            }
            this.jump_to_commit(&target, cx);
            if event.click_count() == 2 {
                match &entry {
                    // Checked out in another working tree: git would refuse it here, so that one opens.
                    Entry::Branch { worktree: Some(path), .. } => this.open_path(path.clone(), cx),
                    Entry::Branch { name, is_head: false, .. } => {
                        this.checkout(CheckoutTarget::Branch(name.clone()), window, cx)
                    }
                    Entry::Remote { name } => this.checkout(CheckoutTarget::Remote(name.clone()), window, cx),
                    _ => {}
                }
            }
        }));
    let menu_target = spec.target.clone();
    row.context_menu(move |menu, _, cx| {
        let ws = workspace.upgrade();
        let tag_remote = ws.as_ref().and_then(|w| w.read(cx).tag_remote());
        let can_rebase = ws
            .as_ref()
            .and_then(|w| w.read(cx).history().map(|h| crate::workspace::rebase_allowed(h, cx)))
            .unwrap_or(false);
        build_menu(menu, &menu_entry, &menu_target, &current, tag_remote, can_rebase, &workspace)
    })
    .into_any_element()
}

type Action = Box<dyn Fn(&mut Workspace, &mut Window, &mut Context<Workspace>)>;

/// The right-click menu of a sidebar row. `target` is the commit the ref points at; `current` the
/// checked-out branch (empty when HEAD is detached); `tag_remote` where tags are pushed to;
/// `can_rebase` whether Settings › Advanced lets the current branch be rebased.
fn build_menu(
    mut menu: PopupMenu,
    entry: &Entry,
    target: &str,
    current: &str,
    tag_remote: Option<String>,
    can_rebase: bool,
    workspace: &WeakEntity<Workspace>,
) -> PopupMenu {
    let item = |label: String, action: Action| {
        let workspace = workspace.clone();
        PopupMenuItem::new(label).on_click(move |_, window, cx| {
            workspace.update(cx, |this, cx| action(this, window, cx)).ok();
        })
    };
    let merge_into = |name: &str| -> Option<PopupMenuItem> {
        (!current.is_empty()).then(|| {
            let (rev, shown) = (name.to_owned(), name.to_owned());
            item(
                format!("Merge {name} into '{current}'"),
                Box::new(move |this, window, cx| this.merge(rev.clone(), shown.clone(), false, window, cx)),
            )
        })
    };
    let rebase_onto = |name: &str| -> Option<PopupMenuItem> {
        (!current.is_empty() && can_rebase).then(|| {
            let (rev, shown) = (name.to_owned(), name.to_owned());
            item(
                format!("Rebase '{current}' onto {name}…"),
                Box::new(move |this, window, cx| this.rebase(rev.clone(), shown.clone(), window, cx)),
            )
        })
    };
    // What `name` changes since it left the current branch, or since a branch to pick.
    let compare = |menu: PopupMenu, name: &str| -> PopupMenu {
        let (with_current, to, pick) = (current.to_owned(), name.to_owned(), name.to_owned());
        let menu = if current.is_empty() || current == name {
            menu
        } else {
            menu.item(item(
                format!("Compare with '{current}'"),
                Box::new(move |this, _, cx| this.compare_branches(with_current.clone(), to.clone(), cx)),
            ))
        };
        menu.item(item(
            "Compare with…".into(),
            Box::new(move |this, window, cx| this.pick_compare(pick.clone(), window, cx)),
        ))
    };
    let new_branch = || {
        let t = target.to_owned();
        item(
            "New branch from here…".into(),
            Box::new(move |this, window, cx| this.open_new_branch(Some(t.clone()), window, cx)),
        )
    };
    let new_tag = || {
        let t = target.to_owned();
        item("New tag here…".into(), Box::new(move |this, window, cx| this.new_tag(t.clone(), window, cx)))
    };
    let copy = |label: &str, text: &str| {
        let text = text.to_owned();
        item(label.to_owned(), Box::new(move |this, window, cx| this.copy(text.clone(), window, cx)))
    };
    match entry {
        Entry::Branch { name, is_head, worktree } => {
            // Checked out here or in another working tree: git checks it out and deletes it in
            // neither; the other one can be opened.
            let busy = *is_head || worktree.is_some();
            if let Some(path) = worktree {
                let open = path.clone();
                menu = menu
                    .item(item(
                        format!("Open the worktree {}", crate::repo_list::name(path)),
                        Box::new(move |this, _, cx| this.open_path(open.clone(), cx)),
                    ))
                    .separator();
            }
            let n = name.clone();
            menu = menu.item(
                item(
                    format!("Checkout {name}"),
                    Box::new(move |this, window, cx| this.checkout(CheckoutTarget::Branch(n.clone()), window, cx)),
                )
                .disabled(busy),
            );
            if !is_head && let Some(m) = merge_into(name) {
                menu = menu.item(m);
            }
            if !is_head && let Some(m) = rebase_onto(name) {
                menu = menu.item(m);
            }
            let (rename, delete) = (name.clone(), name.clone());
            menu = compare(menu.separator(), name);
            menu.separator()
                .item(new_branch())
                .item(new_tag())
                .item(item(
                    "Rename…".into(),
                    Box::new(move |this, window, cx| this.rename_branch(rename.clone(), window, cx)),
                ))
                .item(
                    item(
                        "Delete…".into(),
                        Box::new(move |this, window, cx| this.delete_branch(delete.clone(), window, cx)),
                    )
                    .disabled(busy)
                    .danger(),
                )
                .separator()
                .item(copy("Copy branch name", name))
        }
        Entry::Remote { name } => {
            let n = name.clone();
            menu = menu.item(item(
                format!("Checkout {name}"),
                Box::new(move |this, window, cx| this.checkout(CheckoutTarget::Remote(n.clone()), window, cx)),
            ));
            if let Some(m) = merge_into(name) {
                menu = menu.item(m);
            }
            if let Some(m) = rebase_onto(name) {
                menu = menu.item(m);
            }
            let delete = name.clone();
            menu = compare(menu.separator(), name);
            menu.separator()
                .item(new_branch())
                .item(
                    item(
                        "Delete on the remote…".into(),
                        Box::new(move |this, window, cx| this.delete_remote_branch(delete.clone(), window, cx)),
                    )
                    .danger(),
                )
                .separator()
                .item(copy("Copy branch name", name))
        }
        Entry::Stash { index, message } => {
            let (index, message) = (*index, message.clone());
            menu.item(item(
                "Apply".into(),
                Box::new(move |this, window, cx| this.apply_stash(index, false, window, cx)),
            ))
            .item(item(
                "Pop (apply and drop)".into(),
                Box::new(move |this, window, cx| this.apply_stash(index, true, window, cx)),
            ))
            .separator()
            .item(
                item(
                    "Drop…".into(),
                    Box::new(move |this, window, cx| this.confirm_drop_stash(index, message.clone(), window, cx)),
                )
                .danger(),
            )
        }
        Entry::Tag { name } => {
            let n = name.clone();
            menu = menu.item(item(
                format!("Checkout {name} (detached HEAD)"),
                Box::new(move |this, window, cx| this.checkout(CheckoutTarget::Detached(n.clone()), window, cx)),
            ));
            if let Some(m) = merge_into(name) {
                menu = menu.item(m);
            }
            if !current.is_empty() {
                // A tag is usually behind the branch: what the branch has gained since it.
                let (since, to) = (name.clone(), current.to_owned());
                menu = menu.separator().item(item(
                    format!("Compare '{current}' since {name}"),
                    Box::new(move |this, _, cx| this.compare_branches(since.clone(), to.clone(), cx)),
                ));
            }
            menu = menu.separator().item(new_branch());
            if let Some(remote) = tag_remote {
                let (push, delete_there) = (name.clone(), name.clone());
                menu = menu
                    .item(item(
                        format!("Push to {remote}"),
                        Box::new(move |this, window, cx| this.push_tag(push.clone(), window, cx)),
                    ))
                    .item(
                        item(
                            format!("Delete on {remote}…"),
                            Box::new(move |this, window, cx| this.delete_remote_tag(delete_there.clone(), window, cx)),
                        )
                        .danger(),
                    );
            }
            let delete = name.clone();
            menu.item(
                item("Delete…".into(), Box::new(move |this, window, cx| this.delete_tag(delete.clone(), window, cx)))
                    .danger(),
            )
            .separator()
            .item(copy("Copy tag name", name))
        }
    }
}

trait RowExt {
    fn when_bg(self, on: bool, color: Hsla) -> Self;
    fn when_bold(self, on: bool) -> Self;
}

impl<E: Styled> RowExt for E {
    fn when_bg(self, on: bool, color: Hsla) -> Self {
        if on { self.bg(color) } else { self }
    }

    fn when_bold(self, on: bool) -> Self {
        if on { self.font_weight(FontWeight::SEMIBOLD) } else { self }
    }
}

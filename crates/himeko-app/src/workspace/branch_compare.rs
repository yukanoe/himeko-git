//! Two branches compared as a pull request: what one changes since it left the other, shown with
//! the commit's file tree and diffs, the history and the sidebars folded away to give it room.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _};
use gpui_kit::{
    Context, InteractiveElement as _, ParentElement as _, ScrollStrategy, StatefulInteractiveElement as _, Styled as _,
    Window, div, px,
};
use himeko_core::compare;

use super::Workspace;

/// A comparison shown in place of a commit's details.
pub(crate) struct Comparing {
    /// The branch the other is compared with (a pull request's target).
    pub from: String,
    /// The branch whose changes are shown.
    pub to: String,
    /// The history, the sidebar and the repository list are folded away.
    pub focused: bool,
    /// The commit selected before, selected again on close.
    before: Option<String>,
}

impl Workspace {
    /// Shows what `to` changes since it left `from`, in place of the selected commit.
    pub(crate) fn compare_branches(&mut self, from: String, to: String, cx: &mut Context<Self>) {
        let Some(history) = self.history() else { return };
        let repo = history.repo.clone();
        let before = match &self.compare {
            Some(c) => c.before.clone(),
            None => self.selected.and_then(|ix| history.commits.get(ix)).map(|c| c.id.clone()),
        };
        let focused = self.compare.as_ref().is_none_or(|c| c.focused);
        self.compare = Some(Comparing { from: from.clone(), to: to.clone(), focused, before });
        self.selected = None;
        self.revealing = None;
        self.read_details(move |repo| compare::details(repo, &from, &to), repo, None, None, cx);
    }

    /// Reads the comparison again (after a reload: the branches may have moved).
    pub(super) fn reread_compare(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(c) = &self.compare else { return false };
        let (from, to) = (c.from.clone(), c.to.clone());
        self.compare_branches(from, to, cx);
        true
    }

    fn swap_compare(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = &self.compare {
            let (from, to) = (c.to.clone(), c.from.clone());
            self.compare_branches(from, to, cx);
        }
    }

    pub(super) fn toggle_compare_focus(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = &mut self.compare {
            c.focused = !c.focused;
            cx.notify();
        }
    }

    /// Back to the history as it was: the commit selected before is selected again.
    pub(crate) fn close_compare(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.compare.take() else { return };
        let Some(history) = self.history() else { return };
        let ix = c.before.and_then(|id| history.commits.iter().position(|commit| commit.id == id)).unwrap_or(0);
        if !history.commits.is_empty() {
            self.select_commit(ix, cx);
            self.commit_scroll.scroll_to_item(ix, ScrollStrategy::Center);
        }
        cx.notify();
    }

    /// Lists the other branches, then the tags, to compare `to` with.
    pub(crate) fn pick_compare(&mut self, to: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(history) = self.history() else { return };
        let refs = &history.refs;
        let mut names: Vec<String> = refs.branches.iter().map(|b| b.name.clone()).collect();
        if let Some(default) = &refs.default_branch {
            // The default branch first: what most branches are compared with.
            names.sort_by_key(|n| n != default);
        }
        names.extend(refs.remotes.values().flatten().map(|rb| rb.name.clone()));
        let branch_count = names.len();
        // Tags too: what a branch has gained since a release.
        names.extend(refs.tags.iter().map(|t| t.name.clone()));
        let is_tag: Vec<bool> = (0..names.len()).map(|ix| ix >= branch_count).collect();
        let (names, is_tag): (Vec<String>, Vec<bool>) = names.into_iter().zip(is_tag).filter(|(n, _)| *n != to).unzip();
        let workspace = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, cx| {
            let (hover, muted) = (cx.theme().list_hover, cx.theme().muted_foreground);
            let rows = names.iter().enumerate().map(|(ix, name)| {
                let (from, to, workspace) = (name.clone(), to.clone(), workspace.clone());
                div()
                    .id(("compare-with", ix))
                    .px_2()
                    .py_1()
                    .rounded(px(4.))
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .cursor_pointer()
                    .hover(|s| s.bg(hover))
                    .child(div().flex_none().text_color(muted).child(if is_tag[ix] {
                        IconName::Tag
                    } else {
                        IconName::GitBranch
                    }))
                    .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                    .on_click(move |_, window, cx| {
                        window.close_dialog(cx);
                        let (from, to) = (from.clone(), to.clone());
                        workspace.update(cx, |this, cx| this.compare_branches(from, to, cx)).ok();
                    })
            });
            dialog
                .title(format!("Compare {to} with…"))
                .w(px(420.))
                .child(div().text_sm().text_color(muted).pb_2().child(format!(
                    "Shows what {to} changes since it left the branch or tag picked, as its pull request would."
                )))
                .child(div().flex().flex_col().max_h(px(360.)).overflow_y_scrollbar().children(rows))
        });
    }

    /// Above a comparison's files: which way it goes, and swapping, unfolding or closing it.
    pub(super) fn compare_line(&self, c: &Comparing, cx: &mut Context<Self>) -> gpui_kit::Div {
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let shortcut = if cfg!(target_os = "macos") { "Cmd+Shift+E" } else { "Ctrl+Shift+E" };
        let mono = |text: &str| {
            div()
                .flex_none()
                .font_family(crate::style::MONO)
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .child(text.to_owned())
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
            .border_color(border)
            .text_sm()
            .child(div().flex_none().text_color(muted).child(IconName::GitBranch))
            .child(mono(&c.from))
            .child(div().flex_none().text_color(muted).child("←"))
            .child(mono(&c.to))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(muted)
                    .child(format!("changes on {} since it left {}", c.to, c.from)),
            )
            .child(
                Button::new("compare-swap")
                    .ghost()
                    .small()
                    .icon(IconName::ArrowLeftRight)
                    .tooltip("Show what the other branch changes instead")
                    .on_click(cx.listener(|this, _, _, cx| this.swap_compare(cx))),
            )
            .child(
                Button::new("compare-focus")
                    .ghost()
                    .small()
                    .icon(if c.focused { IconName::Minimize } else { IconName::Maximize })
                    .tooltip(if c.focused {
                        format!("Show the history, the branches and the repositories again (Left or {shortcut})")
                    } else {
                        format!("Fold the history, the branches and the repositories away (Right or {shortcut})")
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_compare_focus(cx))),
            )
            .child(
                Button::new("compare-close")
                    .ghost()
                    .small()
                    .icon(IconName::Close)
                    .tooltip("Close the comparison, back to the history (Esc)")
                    .on_click(cx.listener(|this, _, _, cx| this.close_compare(cx))),
            )
    }
}

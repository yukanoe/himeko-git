//! Tabs of pinned repositories above the main area: shown once a repository is pinned (from the
//! repository list's menu), absent otherwise. An open repository that is not pinned gets a
//! passing tab of its own at the end, in italics, with a pin.

use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, px,
};

use super::Workspace;
use crate::repo_list;

/// A pinned repository's tab being dragged to another place.
pub(crate) struct TabDrag(pub PathBuf);

/// A row of the repository list being dragged to another place.
pub(crate) struct RowDrag(pub PathBuf);

/// What follows the pointer while a tab or a row is dragged: the repository's name.
pub(crate) struct DragGhost(pub gpui_kit::SharedString);

impl gpui_kit::Render for DragGhost {
    fn render(&mut self, _: &mut gpui_kit::Window, cx: &mut Context<Self>) -> impl gpui_kit::IntoElement {
        let theme = cx.theme();
        div()
            .px_3()
            .py_1()
            .rounded(px(6.))
            .border_1()
            .border_color(theme.primary)
            .bg(theme.background)
            .shadow_md()
            .text_sm()
            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
            .child(self.0.clone())
    }
}

impl Workspace {
    /// Pins the repository at `path` as a tab, or unpins it.
    pub(crate) fn set_pinned(&mut self, path: PathBuf, pinned: bool, cx: &mut Context<Self>) {
        self.repo_list.set_pinned(&path, pinned);
        cx.notify();
    }

    /// The tab bar, when a repository is pinned.
    pub(super) fn repo_tabs(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.repo_list.pinned.is_empty() {
            return None;
        }
        let current = self.current_path().map(std::path::Path::to_path_buf);
        let is_current = |p: &PathBuf| current.as_ref().is_some_and(|c| repo_list::same_path(c, p));
        let mut tabs: Vec<(PathBuf, bool)> = self.repo_list.pinned.iter().map(|p| (p.clone(), true)).collect();
        let passing = current.as_ref().filter(|c| !self.repo_list.is_pinned(c));
        if let Some(c) = passing {
            tabs.push((c.clone(), false));
        }
        let theme = cx.theme();
        let (raised, hover, muted, border) = (theme.background, theme.list_hover, theme.muted_foreground, theme.border);
        let primary = theme.primary;
        let active_ix = tabs.iter().position(|(p, _)| is_current(p));
        let workspace = cx.entity().downgrade();
        let mut row: Vec<AnyElement> = Vec::new();
        for (ix, (path, pinned)) in tabs.into_iter().enumerate() {
            // A thin line between two tabs, as in a segmented control; none beside the raised one.
            if ix > 0 && active_ix != Some(ix) && active_ix != Some(ix - 1) {
                row.push(div().flex_none().w(px(1.)).h(px(14.)).bg(muted.opacity(0.35)).into_any_element());
            } else if ix > 0 {
                row.push(div().flex_none().w(px(1.)).into_any_element());
            }
            let active = active_ix == Some(ix);
            let exists = self.repo_list.exists(&path);
            let (open, menu_path) = (path.clone(), path.clone());
            let workspace = workspace.clone();
            let tab = div()
                .id(("repo-tab", ix))
                // Every tab the same width, sharing the whole bar.
                .flex_1()
                .flex_basis(px(0.))
                .min_w(px(80.))
                .h(px(26.))
                .px_3()
                .rounded(px(6.))
                .border_1()
                .border_color(gpui_kit::transparent_black())
                .flex()
                .items_center()
                .justify_center()
                .gap_1()
                .text_sm()
                .cursor_pointer()
                .when(active, |d| {
                    d.bg(raised).border_color(border).shadow_xs().font_weight(gpui_kit::FontWeight::SEMIBOLD)
                })
                .when(!active, |d| d.text_color(muted).hover(|s| s.bg(hover)))
                .when(!pinned, |d| d.italic())
                .when(!exists, |d| d.opacity(0.5))
                // Pinned tabs drag to another place: dropped on a tab, one takes the other's place.
                .when(pinned, |d| {
                    let (dragged, name) = (path.clone(), gpui_kit::SharedString::from(repo_list::name(&path)));
                    d.on_drag(TabDrag(dragged), move |_, _, _, cx| {
                        gpui_kit::AppContext::new(cx, |_| DragGhost(name.clone()))
                    })
                    .drag_over::<TabDrag>(move |s, _, _, _| s.border_color(primary))
                    .on_drop(cx.listener(move |this, d: &TabDrag, _, cx| {
                        this.repo_list.move_pinned(&d.0, ix);
                        cx.notify();
                    }))
                })
                .child(div().min_w_0().truncate().child(repo_list::name(&path)))
                .when(!pinned, |d| {
                    let pin = path.clone();
                    d.child(
                        Button::new(("pin-tab", ix))
                            .ghost()
                            .xsmall()
                            .icon(IconName::Pin)
                            .tooltip("Pin this repository as a tab")
                            .on_click(cx.listener(move |this, _, _, cx| this.set_pinned(pin.clone(), true, cx))),
                    )
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.current_path().is_some_and(|c| repo_list::same_path(c, &open)) {
                        this.open(open.clone(), cx);
                    }
                }))
                .context_menu(move |menu, _, _| {
                    let (reveal, copied, pin) = (menu_path.clone(), menu_path.display().to_string(), menu_path.clone());
                    let (copier, pinner) = (workspace.clone(), workspace.clone());
                    menu.item(PopupMenuItem::new(if pinned { "Unpin" } else { "Pin to tabs" }).on_click(
                        move |_, _, cx| {
                            pinner.update(cx, |this, cx| this.set_pinned(pin.clone(), !pinned, cx)).ok();
                        },
                    ))
                    .separator()
                    .item(
                        PopupMenuItem::new(if cfg!(target_os = "macos") { "Show in Finder" } else { "Show in folder" })
                            .disabled(!exists)
                            .on_click(move |_, _, cx| cx.reveal_path(&reveal)),
                    )
                    .item(PopupMenuItem::new("Copy path").on_click(move |_, window, cx| {
                        copier.update(cx, |this, cx| this.copy(copied.clone(), window, cx)).ok();
                    }))
                })
                .into_any_element();
            row.push(tab);
        }
        // The passing tab's slot stays when there is none, empty: opening an unpinned repository
        // then fills it instead of narrowing every tab.
        if passing.is_none() {
            row.push(div().flex_none().w(px(1.)).into_any_element());
            row.push(div().flex_1().flex_basis(px(0.)).min_w(px(80.)).h(px(26.)).into_any_element());
        }
        Some(
            div()
                .flex_none()
                .px_2()
                .pt_2()
                .child(
                    div()
                        .p(px(3.))
                        .rounded(px(9.))
                        .border_1()
                        .border_color(border)
                        .bg(theme.secondary)
                        .flex()
                        .items_center()
                        .overflow_hidden()
                        .children(row),
                )
                .into_any_element(),
        )
    }
}

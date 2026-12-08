//! Cleaning up local branches whose upstream was deleted on the remote (`[gone]`).

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, WindowExt as _};
use gpui_kit::{Anchor, AppContext as _, Context, ParentElement as _, Styled as _, Window, div, px};
use himeko_core::gone::{self, GoneBranch, MergeState};

use super::{Report, Workspace};

impl Workspace {
    /// The current repository has a gone branch (the menus offer the cleanup only then).
    pub(crate) fn has_gone_branches(&self) -> bool {
        self.history().is_some_and(|h| h.refs.branches.iter().any(|b| b.upstream_gone && !b.checked_out()))
    }

    /// Works out how merged each gone branch is, then lists them to pick which to delete: the
    /// merged and squash-merged ones are ticked, the others not.
    pub(crate) fn clean_gone_branches(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(history) = self.history() else { return };
        let (repo, refs) = (history.repo.clone(), history.refs.clone());
        let workspace = cx.entity().downgrade();
        let window_handle = window.window_handle();
        cx.spawn(async move |_, cx| {
            let listed = cx.background_executor().spawn(async move { gone::list(&repo, &refs) }).await;
            cx.update_window(window_handle, |_, window, cx| {
                workspace.update(cx, |this, cx| match listed {
                    Ok(branches) if branches.is_empty() => window.push_notification(
                        Notification::info("No gone branches to clean up").placement(Anchor::BottomRight),
                        cx,
                    ),
                    Ok(branches) => this.pick_gone_branches(branches, window, cx),
                    Err(e) => window
                        .push_notification(Notification::error(format!("{e:#}")).placement(Anchor::BottomRight), cx),
                })
            })
            .ok();
        })
        .detach();
    }

    fn pick_gone_branches(&mut self, branches: Vec<GoneBranch>, window: &mut Window, cx: &mut Context<Self>) {
        let ticked = Rc::new(RefCell::new(branches.iter().map(|b| b.state.is_safe()).collect::<Vec<_>>()));
        let branches = Rc::new(branches);
        let workspace = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, cx| {
            let (muted, warning) = (cx.theme().muted_foreground, crate::style::modified_fg(cx));
            let count = ticked.borrow().iter().filter(|t| **t).count();
            let rows = branches.iter().enumerate().map(|(ix, b)| {
                let (note, color) = match b.state {
                    MergeState::Merged => ("merged".to_owned(), muted),
                    MergeState::SquashMerged => ("squash-merged".to_owned(), muted),
                    MergeState::Unmerged(n) => (
                        format!("{n} commit{} on no other branch, lost if deleted", if n == 1 { "" } else { "s" }),
                        warning,
                    ),
                };
                let checked = ticked.borrow()[ix];
                let ticked = ticked.clone();
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Checkbox::new(("gone", ix)).label(b.name.clone()).checked(checked).on_click(
                        move |on, window, _| {
                            ticked.borrow_mut()[ix] = *on;
                            window.refresh();
                        },
                    ))
                    .child(div().flex_1().min_w_0().truncate().text_xs().text_color(color).child(note))
            });
            let (to_delete, branches_now, workspace) = (ticked.clone(), branches.clone(), workspace.clone());
            dialog
                .title("Clean up gone branches")
                .w(px(520.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(div().text_sm().text_color(muted).child(
                            "These branches were deleted on their remote. Only the local branches are deleted here.",
                        ))
                        .child(div().flex().flex_col().gap_1p5().max_h(px(320.)).overflow_y_scrollbar().children(rows)),
                )
                .footer(
                    DialogFooter::new()
                        .child(Button::new("cancel").label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)))
                        .child(
                            Button::new("delete")
                                .danger()
                                .label(format!("Delete {count}"))
                                .disabled(count == 0)
                                .on_click(move |_, window, cx| {
                                    let names: Vec<String> = (branches_now.iter().zip(to_delete.borrow().iter()))
                                        .filter(|(_, t)| **t)
                                        .map(|(b, _)| b.name.clone())
                                        .collect();
                                    window.close_dialog(cx);
                                    workspace
                                        .update(cx, |this, cx| {
                                            this.run_op(
                                                move |repo| gone::delete(repo, &names).map(Report::Done),
                                                window,
                                                cx,
                                            )
                                        })
                                        .ok();
                                }),
                        ),
                )
        });
    }
}

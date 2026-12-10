//! The Local Changes view: unstaged and staged files, the selected one's diff, and the commit
//! message box. Double-click a file (or use its menu, or the section buttons) to move it between
//! the two lists.

use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Textarea;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::{Disableable as _, Sizable as _, h_resizable, resizable_panel};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, UniformListScrollHandle, Window, div, px, uniform_list,
};
use himeko_core::binary;
use himeko_core::details::{ChangeKind, FileChange};
use himeko_core::worktree::{self, HunkAction, WorkingChanges};

use super::{HunkButtons, Pending, Report, View, Workspace};
use crate::details_pane;

/// A file of the Local Changes view: which list, and its path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeSel {
    pub staged: bool,
    pub path: String,
}

impl Workspace {
    pub(crate) fn set_view(&mut self, view: View, cx: &mut Context<Self>) {
        if self.view == view {
            return;
        }
        self.view = view;
        if view == View::Changes {
            self.reselect_change(cx);
        }
        cx.notify();
    }

    fn changes(&self) -> Option<&WorkingChanges> {
        self.history().map(|h| &h.changes)
    }

    /// After a load: keeps the selected file (following it to the other list when it moved
    /// there), else selects the first one; loads its diff again since the file may have changed.
    pub(super) fn reselect_change(&mut self, cx: &mut Context<Self>) {
        let Some(changes) = self.changes() else { return };
        let find = |staged: bool, path: &str| {
            let list = if staged { &changes.staged } else { &changes.unstaged };
            list.iter().any(|f| f.path == path).then(|| ChangeSel { staged, path: path.to_owned() })
        };
        let next = self
            .change_sel
            .as_ref()
            .and_then(|s| find(s.staged, &s.path).or_else(|| find(!s.staged, &s.path)))
            .or_else(|| changes.unstaged.first().map(|f| ChangeSel { staged: false, path: f.path.clone() }))
            .or_else(|| changes.staged.first().map(|f| ChangeSel { staged: true, path: f.path.clone() }));
        match next {
            Some(sel) => self.select_change(sel, true, cx),
            None => {
                self.change_sel = None;
                self.change_diff = Pending::None;
                self._change_diff_load = None;
            }
        }
    }

    /// Shows `sel`'s diff; `keep_shown` keeps the current diff on screen while reloading it.
    fn select_change(&mut self, sel: ChangeSel, keep_shown: bool, cx: &mut Context<Self>) {
        let Some(history) = self.history() else { return };
        let list = if sel.staged { &history.changes.staged } else { &history.changes.unstaged };
        let Some(file) = list.iter().find(|f| f.path == sel.path).cloned() else { return };
        let repo = history.repo.clone();
        let same = self.change_sel.as_ref() == Some(&sel);
        if !(same && keep_shown) {
            self.change_diff = Pending::Loading;
            self.change_diff_scroll = UniformListScrollHandle::new();
        }
        let staged = sel.staged;
        self.change_sel = Some(sel);
        let dark = crate::style::is_dark(cx);
        cx.notify();
        self._change_diff_load = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    worktree::diff(&repo, &file, staged).map(|d| {
                        crate::diff_view::decorate_file(&file.path, d, dark, |bytes| {
                            binary::load(&repo, binary::worktree_sides(&file, staged), bytes)
                        })
                    })
                })
                .await;
            this.update(cx, |this, cx| {
                this.change_diff = match result {
                    Ok(d) => Pending::Loaded(Rc::new(d)),
                    Err(e) => Pending::Failed(format!("{e:#}").into()),
                };
                cx.notify();
            })
            .ok();
        }));
    }

    /// Stages (or, with `staged`, unstages) `paths`.
    fn move_files(&mut self, paths: Vec<String>, staged: bool, window: &mut Window, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        self.run_op(
            move |repo| {
                if staged {
                    worktree::unstage(repo, &paths)?
                } else {
                    worktree::stage(repo, &paths)?
                }
                Ok(Report::Quiet)
            },
            window,
            cx,
        );
    }

    /// Asks, then throws away the unstaged changes of `files`.
    fn discard(&mut self, files: Vec<FileChange>, window: &mut Window, cx: &mut Context<Self>) {
        if files.is_empty() {
            return;
        }
        let title = match files.as_slice() {
            [one] => format!("Discard the changes to {}?", one.path),
            many => format!("Discard the changes to {} files?", many.len()),
        };
        let untracked = files.iter().filter(|f| f.kind == ChangeKind::Untracked).count();
        let description = if untracked == files.len() {
            "New (untracked) files are deleted."
        } else if untracked > 0 {
            "The unstaged changes are lost; new (untracked) files are deleted. Staged changes stay."
        } else {
            "The unstaged changes are lost. Staged changes stay."
        };
        let files = Rc::new(files);
        self.confirm(
            title.into(),
            description.into(),
            "Discard",
            Rc::new(move |this, window, cx| {
                let files: Vec<FileChange> = files.as_ref().clone();
                this.run_op(move |repo| worktree::discard(repo, &files).map(|_| Report::Quiet), window, cx);
            }),
            window,
            cx,
        );
    }

    /// Stages, unstages or discards one hunk of `path`; discarding asks first.
    fn hunk(&mut self, path: String, hunk: usize, action: HunkAction, window: &mut Window, cx: &mut Context<Self>) {
        let run: Rc<dyn Fn(&mut Workspace, &mut Window, &mut Context<Workspace>)> = Rc::new(move |this, window, cx| {
            let path = path.clone();
            this.run_op(move |repo| worktree::apply_hunk(repo, &path, hunk, action).map(|_| Report::Quiet), window, cx);
        });
        if action == HunkAction::Discard {
            self.confirm(
                "Discard this hunk?".into(),
                "Its lines go back to how they are staged (or committed). The change is lost.".into(),
                "Discard",
                run,
                window,
                cx,
            );
        } else {
            run(self, window, cx);
        }
    }

    /// The buttons on each hunk of the shown diff; none for a new or conflicted file, which is
    /// staged whole.
    fn hunk_buttons(&self, cx: &mut Context<Self>) -> Option<HunkButtons> {
        let sel = self.change_sel.clone()?;
        let changes = self.changes()?;
        let list = if sel.staged { &changes.staged } else { &changes.unstaged };
        let file = list.iter().find(|f| f.path == sel.path)?;
        if matches!(file.kind, ChangeKind::Untracked | ChangeKind::Conflicted) {
            return None;
        }
        let workspace = cx.entity().downgrade();
        let actions: &'static [(HunkAction, &'static str)] = if sel.staged {
            &[(HunkAction::Unstage, "Unstage")]
        } else {
            &[(HunkAction::Stage, "Stage"), (HunkAction::Discard, "Discard")]
        };
        Some(Rc::new(move |hunk, cx: &mut App| {
            let theme = cx.theme();
            let (hover, fg, border) = (theme.list_hover, theme.foreground, theme.border);
            div()
                .flex()
                .gap_1()
                .children(actions.iter().map(|&(action, label)| {
                    let (workspace, path) = (workspace.clone(), sel.path.clone());
                    div()
                        .id(gpui_kit::SharedString::from(format!("hunk-{label}-{hunk}")))
                        .h(px(16.))
                        .px_1p5()
                        .flex()
                        .items_center()
                        .rounded(px(3.))
                        .border_1()
                        .border_color(border)
                        .text_xs()
                        .text_color(fg)
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .child(label)
                        .on_click(move |_, window, cx| {
                            let path = path.clone();
                            workspace.update(cx, |this, cx| this.hunk(path, hunk, action, window, cx)).ok();
                        })
                }))
                .into_any_element()
        }))
    }

    pub(super) fn commit_staged(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let message = self.commit_message.read(cx).value().to_string();
        if message.trim().is_empty() || self.changes().is_none_or(|c| c.staged.is_empty()) {
            return;
        }
        let input = self.commit_message.clone();
        self.run_op_then(
            move |repo| worktree::commit(repo, &message).map(Report::Done),
            move |_, ok, window, cx| {
                if ok {
                    input.update(cx, |state, cx| state.set_value("", window, cx));
                }
            },
            window,
            cx,
        );
    }

    /// The whole view, in place of the history and the commit details.
    pub(super) fn changes_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(changes) = self.changes().cloned() else { return details_pane::note("", cx) };
        let message_empty = self.commit_message.read(cx).value().trim().is_empty();
        let can_commit = !changes.staged.is_empty() && !message_empty;
        let left = div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.section("Unstaged", false, &changes.unstaged, cx))
            .child(self.section("Staged", true, &changes.staged, cx))
            .child(
                div()
                    .flex_none()
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(Textarea::new(&self.commit_message).h(px(84.)))
                    .child(
                        div().flex().justify_end().child(
                            Button::new("commit")
                                .primary()
                                .label(match changes.staged.len() {
                                    0 => "Commit".to_owned(),
                                    1 => "Commit 1 file".to_owned(),
                                    n => format!("Commit {n} files"),
                                })
                                .disabled(!can_commit)
                                .tooltip(if cfg!(target_os = "macos") {
                                    "Commit the staged changes (Cmd+Enter in the message)"
                                } else {
                                    "Commit the staged changes (Ctrl+Enter in the message)"
                                })
                                .on_click(cx.listener(|this, _, window, cx| this.commit_staged(window, cx))),
                        ),
                    ),
            );
        h_resizable("changes-split")
            .child(resizable_panel().size(px(460.)).child(left))
            .child(resizable_panel().child(self.change_diff_view(&changes, cx)))
            .into_any_element()
    }

    /// A list with its title, count and the button that moves every file to the other list.
    fn section(&self, title: &'static str, staged: bool, files: &[FileChange], cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let all: Vec<String> = files.iter().map(|f| f.path.clone()).collect();
        let header = div()
            .flex_none()
            .h(px(32.))
            .pl_3()
            .pr_1()
            .flex()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(theme.border)
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.muted_foreground)
            .child(div().flex_1().child(format!("{} ({})", title.to_uppercase(), files.len())))
            .when(!staged, |d| {
                let discardable: Vec<FileChange> =
                    files.iter().filter(|f| f.kind != ChangeKind::Conflicted).cloned().collect();
                d.child(
                    Button::new("discard-all")
                        .ghost()
                        .small()
                        .label("Discard all…")
                        .disabled(discardable.is_empty())
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.discard(discardable.clone(), window, cx)),
                        ),
                )
            })
            .child(
                Button::new(if staged { "unstage-all" } else { "stage-all" })
                    .ghost()
                    .small()
                    .label(if staged { "Unstage all" } else { "Stage all" })
                    .disabled(files.is_empty())
                    .on_click(cx.listener(move |this, _, window, cx| this.move_files(all.clone(), staged, window, cx))),
            );
        let rows: Rc<Vec<FileChange>> = Rc::new(files.to_vec());
        let list = uniform_list(
            if staged { "staged" } else { "unstaged" },
            rows.len(),
            cx.processor(move |this, range: Range<usize>, _window, cx| {
                range
                    .map(|ix| {
                        let file = &rows[ix];
                        let sel = ChangeSel { staged, path: file.path.clone() };
                        let selected = this.change_sel.as_ref() == Some(&sel);
                        let path = file.path.clone();
                        let menu_path = path.clone();
                        let menu_file = file.clone();
                        let workspace = cx.entity().downgrade();
                        details_pane::striped(details_pane::change_row(file, selected, cx), ix, cx)
                            .id(ix)
                            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                                this.set_copy_target(super::CopyTarget::Name(path.clone()), window, cx);
                                if event.click_count() == 2 {
                                    this.move_files(vec![path.clone()], staged, window, cx);
                                } else {
                                    this.select_change(sel.clone(), false, cx);
                                }
                            }))
                            .context_menu(move |menu, _, _| {
                                let (workspace, path) = (workspace.clone(), menu_path.clone());
                                let discard_target = workspace.clone();
                                let file = menu_file.clone();
                                let menu =
                                    menu.item(PopupMenuItem::new(if staged { "Unstage" } else { "Stage" }).on_click(
                                        move |_, window, cx| {
                                            let path = path.clone();
                                            workspace
                                                .update(cx, |this, cx| this.move_files(vec![path], staged, window, cx))
                                                .ok();
                                        },
                                    ));
                                let mut menu = menu;
                                if !staged && file.kind != ChangeKind::Conflicted {
                                    let target = discard_target.clone();
                                    let file = file.clone();
                                    menu = menu.item(PopupMenuItem::new("Discard changes…").danger().on_click(
                                        move |_, window, cx| {
                                            let file = file.clone();
                                            target.update(cx, |this, cx| this.discard(vec![file], window, cx)).ok();
                                        },
                                    ));
                                }
                                super::file_menu(menu.separator(), &file.path, &discard_target)
                            })
                    })
                    .collect()
            }),
        )
        .track_scroll(if staged { &self.staged_scroll } else { &self.unstaged_scroll })
        .size_full();
        let body = if files.is_empty() {
            div()
                .size_full()
                .px_3()
                .py_2()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(if staged {
                    "Nothing staged. Double-click a file above to stage it."
                } else {
                    "No unstaged changes."
                })
                .into_any_element()
        } else {
            super::with_scrollbars(
                list.into_any_element(),
                if staged { &self.staged_scroll } else { &self.unstaged_scroll },
                false,
            )
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }

    fn change_diff_view(&self, changes: &WorkingChanges, cx: &mut Context<Self>) -> AnyElement {
        match &self.change_diff {
            Pending::None => details_pane::note(
                if changes.is_empty() { "No local changes: the working tree matches HEAD." } else { "Select a file" },
                cx,
            ),
            Pending::Loading => details_pane::note("Loading diff…", cx),
            Pending::Failed(e) => details_pane::note(e.clone(), cx),
            Pending::Loaded(d) => {
                let buttons = self.hunk_buttons(cx);
                let on_number = self.line_number_click(&d.path, cx);
                let found = self.found_in(d, cx).map(|hits| (self.current_hit(&hits), hits));
                let bar = self.diff_bar(d, false, cx);
                let list =
                    super::diff_list("change-diff", d.clone(), &self.change_diff_scroll, buttons, on_number, found, cx);
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(bar)
                    .child(div().flex_1().min_h_0().child(list))
                    .into_any_element()
            }
        }
    }
}

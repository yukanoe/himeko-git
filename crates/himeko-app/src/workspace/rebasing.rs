//! Rebasing the current branch onto a branch or commit, and going on from a rebase that stopped.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, WindowExt as _};
use gpui_kit::{Anchor, App, AppContext as _, Context, ParentElement as _, SharedString, Styled as _, Window, div, px};
use himeko_core::rebase::{self, RebaseOutcome, Rewrite};

use super::{Report, Workspace};
use crate::commit_list::History;

/// Settings › Advanced lets the checked-out branch be rebased: rebasing is on, and the branch is
/// not the repository's default one unless that is allowed too. A detached HEAD is never offered.
pub(crate) fn rebase_allowed(history: &History, cx: &App) -> bool {
    let p = crate::prefs::get(cx);
    let Some(branch) = history.branch.as_deref() else { return false };
    p.allow_rebase && (p.allow_rebase_default || history.refs.default_branch.as_deref() != Some(branch))
}

fn report(outcome: RebaseOutcome, done: String) -> Report {
    match outcome {
        RebaseOutcome::UpToDate => Report::Done("Already up to date: nothing to rebase".into()),
        RebaseOutcome::Rebased => Report::Done(done),
        RebaseOutcome::Conflicts(files) => Report::Warning(format!(
            "The rebase stopped on {} conflicted file{}",
            files.len(),
            if files.len() == 1 { "" } else { "s" }
        )),
    }
}

impl Workspace {
    /// Works out what a rebase of the current branch onto `rev` (shown as `name`) rewrites, then
    /// asks. Rebased commits get new ids: when some are already on a remote, the dialog says what
    /// that means and needs a box ticked first.
    pub(crate) fn rebase(&mut self, rev: String, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(history) = self.history() else { return };
        if !rebase_allowed(history, cx) {
            return;
        }
        let Some(branch) = history.branch.clone() else { return };
        let repo = history.repo.clone();
        let workspace = cx.entity().downgrade();
        let window_handle = window.window_handle();
        let onto = rev.clone();
        cx.spawn(async move |_, cx| {
            let counted = cx.background_executor().spawn(async move { rebase::rewrite(&repo, &onto) }).await;
            cx.update_window(window_handle, |_, window, cx| {
                workspace.update(cx, |this, cx| match counted {
                    Ok(rewrite) => this.confirm_rebase(rev, name, branch, rewrite, window, cx),
                    Err(e) => window
                        .push_notification(Notification::error(format!("{e:#}")).placement(Anchor::BottomRight), cx),
                })
            })
            .ok();
        })
        .detach();
    }

    fn confirm_rebase(
        &mut self,
        rev: String,
        name: String,
        branch: String,
        rewrite: Rewrite,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let plural = |n: usize| if n == 1 { "commit" } else { "commits" };
        let title: SharedString = format!("Rebase '{branch}' onto {name}?").into();
        let summary: SharedString = if rewrite.replayed == 0 {
            format!("'{branch}' has no commits that {name} lacks: it is moved up to {name}, nothing is rewritten.")
                .into()
        } else {
            format!(
                "The {} {} of '{branch}' that {name} does not have {} replayed on top of it, as new commits. \
                 The old ones can still be brought back from the reflog.",
                rewrite.replayed,
                plural(rewrite.replayed),
                if rewrite.replayed == 1 { "is" } else { "are" },
            )
            .into()
        };
        let risk: Option<SharedString> = (rewrite.pushed > 0).then(|| {
            let force = if crate::prefs::get(cx).allow_force_push {
                "a force push"
            } else {
                "a force push (off in Settings › Advanced)"
            };
            format!(
                "{} of them {} already on a remote. Once rebased, '{branch}' and the remote diverge: putting the new \
                 commits there takes {force}, and anyone who built on the old ones has to move their work over.",
                rewrite.pushed,
                if rewrite.pushed == 1 { "is" } else { "are" },
            )
            .into()
        });
        let run = move |this: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>| {
            let (rev, name, branch) = (rev.clone(), name.clone(), branch.clone());
            this.run_op(
                move |repo| Ok(report(rebase::rebase(repo, &rev)?, format!("Rebased '{branch}' onto {name}"))),
                window,
                cx,
            );
        };
        let Some(risk) = risk else {
            self.ask(title, summary, "Rebase", ButtonVariant::Primary, Rc::new(run), window, cx);
            return;
        };
        // Not ticked at first, and never remembered: each time is a decision of its own.
        let accepted = Rc::new(Cell::new(false));
        let workspace = cx.entity().downgrade();
        let run = Rc::new(run);
        window.open_dialog(cx, move |dialog, _, cx| {
            let danger = cx.theme().danger;
            let (accepted_now, workspace, run) = (accepted.clone(), workspace.clone(), run.clone());
            dialog
                .title(title.clone())
                .w(px(560.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(div().text_sm().child(summary.clone()))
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
                            Checkbox::new("accept-rebase-risk")
                                .label("I understand pushed commits will be rewritten")
                                .checked(accepted.get())
                                .on_click({
                                    let accepted = accepted.clone();
                                    move |checked, window, _| {
                                        accepted.set(*checked);
                                        window.refresh();
                                    }
                                }),
                        ),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("rebase-cancel")
                                .label("Cancel")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("rebase-start")
                                .label("Rebase")
                                .danger()
                                .disabled(!accepted_now.get())
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    let run = run.clone();
                                    workspace.update(cx, |this, cx| run(this, window, cx)).ok();
                                }),
                        ),
                )
        });
    }

    pub(crate) fn continue_rebase(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.run_op(|repo| Ok(report(rebase::continue_rebase(repo)?, "Rebase finished".into())), window, cx);
    }

    /// Skipping drops the stopped commit's changes, so it asks first.
    pub(crate) fn confirm_skip_rebase(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let subject = self.history().and_then(|h| h.rebase.as_ref()).map(|r| r.subject.clone()).unwrap_or_default();
        self.confirm(
            "Skip this commit?".into(),
            format!("“{subject}” is left out of the rebased branch, with its changes. The rebase goes on with the next commit.")
                .into(),
            "Skip commit",
            Rc::new(|this, window, cx| {
                this.run_op(|repo| Ok(report(rebase::skip(repo)?, "Rebase finished".into())), window, cx);
            }),
            window,
            cx,
        );
    }

    pub(crate) fn confirm_abort_rebase(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm(
            "Abort the rebase?".into(),
            "The branch goes back to where it was before the rebase. Conflict resolutions made so far are lost.".into(),
            "Abort rebase",
            Rc::new(|this, window, cx| {
                this.run_op(|repo| rebase::abort(repo).map(|_| Report::Done("Rebase aborted".into())), window, cx);
            }),
            window,
            cx,
        );
    }
}

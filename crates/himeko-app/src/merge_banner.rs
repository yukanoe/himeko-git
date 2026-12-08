//! Shown under the toolbar while a merge or a rebase is stopped on conflicts: what is going on,
//! each conflicted file with ways to resolve it, and the buttons to finish or abort.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::{
    Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, hsla, px,
};
use himeko_core::merge::{MergeState, Side};
use himeko_core::rebase::RebaseState;

use crate::style::MONO;
use crate::workspace::Workspace;

pub fn render(state: &MergeState, cx: &mut Context<Workspace>) -> impl IntoElement + use<> {
    let muted = cx.theme().muted_foreground;
    let count = state.conflicts.len();
    let status: SharedString = match count {
        0 => "All conflicts resolved: commit the merge to finish it.".into(),
        1 => "1 file is in conflict.".into(),
        n => format!("{n} files are in conflict.").into(),
    };

    let header = div()
        .flex()
        .items_center()
        .gap_3()
        .child(div().font_weight(FontWeight::SEMIBOLD).child(state.title.clone()))
        .child(div().flex_1().text_sm().text_color(muted).child(status))
        .child(
            Button::new("commit-merge")
                .primary()
                .small()
                .label("Commit merge")
                .disabled(count > 0)
                .on_click(cx.listener(|this, _, window, cx| this.commit_merge(window, cx))),
        )
        .child(
            Button::new("abort-merge")
                .danger()
                .small()
                .label("Abort merge…")
                .on_click(cx.listener(|this, _, window, cx| this.confirm_abort_merge(window, cx))),
        );
    frame(header, conflict_rows(&state.conflicts, ("Use ours", "Use theirs"), cx), cx)
}

/// The rebase stopped on commit `step` of `total`: Continue once its conflicts are resolved, Skip
/// to leave the commit out, or Abort.
pub fn render_rebase(state: &RebaseState, cx: &mut Context<Workspace>) -> impl IntoElement + use<> {
    let muted = cx.theme().muted_foreground;
    let count = state.conflicts.len();
    let status: SharedString = match count {
        0 => "Conflicts resolved: continue with the next commit.".into(),
        1 => "1 file is in conflict.".into(),
        n => format!("{n} files are in conflict.").into(),
    };
    let what = state.branch.as_deref().map_or_else(|| "HEAD".to_owned(), |b| format!("'{b}'"));
    let onto = &state.onto[..state.onto.len().min(8)];
    let progress = if state.total > 0 { format!(" ({}/{})", state.step, state.total) } else { String::new() };
    let title = format!("Rebasing {what} onto {onto}{progress}");
    let subject = (!state.subject.is_empty()).then(|| format!("Stopped at “{}”.", state.subject));
    let header = div()
        .flex()
        .items_center()
        .gap_3()
        .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(title))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .gap_2()
                .text_sm()
                .text_color(muted)
                .children(subject.map(|s| div().min_w_0().truncate().child(s)))
                .child(div().flex_none().child(status)),
        )
        .child(
            Button::new("continue-rebase")
                .primary()
                .small()
                .label("Continue")
                .disabled(count > 0)
                .on_click(cx.listener(|this, _, window, cx| this.continue_rebase(window, cx))),
        )
        .child(
            Button::new("skip-rebase")
                .small()
                .label("Skip commit…")
                .on_click(cx.listener(|this, _, window, cx| this.confirm_skip_rebase(window, cx))),
        )
        .child(
            Button::new("abort-rebase")
                .danger()
                .small()
                .label("Abort rebase…")
                .on_click(cx.listener(|this, _, window, cx| this.confirm_abort_rebase(window, cx))),
        );
    // While rebasing, "ours" is what the branch is rebased onto and "theirs" the replayed commit.
    frame(header, conflict_rows(&state.conflicts, ("Use target's", "Use commit's"), cx), cx)
}

type FileAction = fn(&mut Workspace, String, &mut Window, &mut Context<Workspace>);

/// A row per conflicted file: take one side's version, open it, or mark it resolved.
fn conflict_rows(
    conflicts: &[String],
    (ours, theirs): (&'static str, &'static str),
    cx: &mut Context<Workspace>,
) -> Vec<Div> {
    conflicts
        .iter()
        .enumerate()
        .map(|(ix, path)| {
            let action = |id: &str, label: &'static str, f: FileAction| {
                let path = path.clone();
                Button::new(SharedString::from(format!("{id}-{ix}")))
                    .ghost()
                    .small()
                    .label(label)
                    .on_click(cx.listener(move |this, _, window, cx| f(this, path.clone(), window, cx)))
            };
            div()
                .h(px(28.))
                .flex()
                .items_center()
                .gap_1()
                .child(div().flex_1().min_w_0().truncate().font_family(MONO).text_sm().child(path.clone()))
                .child(action("ours", ours, |this, p, w, cx| this.take_side(p, Side::Ours, w, cx)))
                .child(action("theirs", theirs, |this, p, w, cx| this.take_side(p, Side::Theirs, w, cx)))
                .child(action("open", "Open", |this, p, w, cx| this.open_file(&p, w, cx)))
                .child(action("resolved", "Mark resolved", |this, p, w, cx| this.mark_resolved(p, w, cx)))
        })
        .collect()
}

/// The banner's tinted band around `header` and the conflict rows.
fn frame(header: Div, rows: Vec<Div>, cx: &mut Context<Workspace>) -> Stateful<Div> {
    let theme = cx.theme();
    let dark = theme.is_dark();
    let tint = hsla(38. / 360., 0.9, if dark { 0.5 } else { 0.55 }, if dark { 0.14 } else { 0.12 });
    div()
        .id("merge-banner")
        .flex_none()
        .px_3()
        .py_2()
        .flex()
        .flex_col()
        .gap_1()
        .bg(tint)
        .border_b_1()
        .border_color(theme.border)
        .child(header)
        .child(div().id("conflicts").max_h(px(150.)).overflow_y_scroll().children(rows))
}

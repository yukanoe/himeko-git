//! Branch and tag actions from the context menus: rename, delete (local and on a remote), tags,
//! and copying names and ids.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _};
use gpui_kit::{
    Anchor, App, AppContext as _, ClipboardItem, Context, Entity, Focusable as _, ParentElement as _, SharedString,
    Styled as _, Window, div, px,
};
use himeko_core::{ops, remote};

use super::{NetKind, Report, Workspace};

/// One text field of [`Workspace::prompt`]: its placeholder and starting text.
pub(super) struct Field {
    pub placeholder: &'static str,
    pub value: String,
}

type Submit = Rc<dyn Fn(Vec<String>, &mut Workspace, &mut Window, &mut Context<Workspace>)>;

impl Workspace {
    /// A dialog with text fields; `submit` gets their values once OK is pressed with the first one
    /// filled in.
    pub(super) fn prompt(
        &mut self,
        title: SharedString,
        note: Option<SharedString>,
        fields: Vec<Field>,
        ok: &'static str,
        submit: Submit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let inputs: Vec<Entity<InputState>> = fields
            .into_iter()
            .map(|f| {
                cx.new(|cx| {
                    let mut state = InputState::new(window, cx).placeholder(f.placeholder);
                    if !f.value.is_empty() {
                        state.set_value(f.value, window, cx);
                    }
                    state
                })
            })
            .collect();
        let focused = Rc::new(Cell::new(false));
        let workspace = cx.entity().downgrade();
        // Submits unless the first field is empty; true when the dialog may close.
        let send: Rc<dyn Fn(&mut Window, &mut App) -> bool> = {
            let inputs = inputs.clone();
            Rc::new(move |window, cx| {
                let values: Vec<String> = inputs.iter().map(|i| i.read(cx).value().trim().to_owned()).collect();
                if values[0].is_empty() {
                    return false;
                }
                let submit = submit.clone();
                workspace.update(cx, |this, cx| submit(values, this, window, cx)).ok();
                true
            })
        };
        window.open_dialog(cx, move |dialog, window, cx| {
            if !focused.replace(true) {
                inputs[0].focus_handle(cx).focus(window, cx);
            }
            let muted = cx.theme().muted_foreground;
            let (on_ok, on_button) = (send.clone(), send.clone());
            dialog
                .title(title.clone())
                .w(px(440.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .children(inputs.iter().map(Input::new))
                        .children(note.clone().map(|n| div().text_sm().text_color(muted).child(n))),
                )
                .on_ok(move |_, window, cx| on_ok(window, cx))
                .footer(
                    DialogFooter::new()
                        .child(Button::new("cancel").label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)))
                        .child(Button::new("ok").primary().label(ok).on_click(move |_, window, cx| {
                            if on_button(window, cx) {
                                window.close_dialog(cx);
                            }
                        })),
                )
        });
    }

    /// Asks before something that loses work or touches a remote.
    pub(super) fn confirm(
        &mut self,
        title: SharedString,
        description: SharedString,
        ok: &'static str,
        action: Rc<dyn Fn(&mut Workspace, &mut Window, &mut Context<Workspace>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ask(title, description, ok, ButtonVariant::Danger, action, window, cx);
    }

    /// [`Self::confirm`] with an OK button of `variant`: primary for a change that loses nothing.
    pub(super) fn ask(
        &mut self,
        title: SharedString,
        description: SharedString,
        ok: &'static str,
        variant: ButtonVariant,
        action: Rc<dyn Fn(&mut Workspace, &mut Window, &mut Context<Workspace>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let workspace = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (workspace, action) = (workspace.clone(), action.clone());
            alert
                .title(title.clone())
                .description(description.clone())
                .show_cancel(true)
                .ok_text(ok)
                .ok_variant(variant)
                .on_ok(move |_, window, cx| {
                    let action = action.clone();
                    workspace.update(cx, |this, cx| action(this, window, cx)).ok();
                    true
                })
        });
    }

    pub(crate) fn rename_branch(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let old = name.clone();
        self.prompt(
            format!("Rename {name}").into(),
            None,
            vec![Field { placeholder: "New name", value: name }],
            "Rename",
            Rc::new(move |values, this, window, cx| {
                let (old, new) = (old.clone(), values[0].clone());
                if new != old {
                    this.run_op(move |repo| ops::rename_branch(repo, &old, &new).map(Report::Done), window, cx);
                }
            }),
            window,
            cx,
        );
    }

    /// Asks, then deletes local branch `name`. When git refuses because its commits are on no
    /// other branch, asks again whether to delete it anyway.
    pub(crate) fn delete_branch(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let n = name.clone();
        self.confirm(
            format!("Delete branch {name}?").into(),
            "Only the local branch is deleted; nothing changes on a remote.".into(),
            "Delete",
            Rc::new(move |this, window, cx| {
                let (name, not_merged) = (n.clone(), Arc::new(AtomicBool::new(false)));
                let flag = not_merged.clone();
                let again = name.clone();
                this.run_op_then(
                    move |repo| match ops::delete_branch(repo, &name, false) {
                        Err(e) if format!("{e:#}").contains(ops::NOT_MERGED) => {
                            flag.store(true, Ordering::SeqCst);
                            Ok(Report::Quiet)
                        }
                        other => other.map(Report::Done),
                    },
                    move |this, _, window, cx| {
                        if not_merged.load(Ordering::SeqCst) {
                            this.force_delete_branch(again.clone(), window, cx);
                        }
                    },
                    window,
                    cx,
                );
            }),
            window,
            cx,
        );
    }

    fn force_delete_branch(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let n = name.clone();
        self.confirm(
            format!("{name} is not merged").into(),
            "Some of its commits are on no other branch. If you delete it anyway, they can only be found in the reflog.".into(),
            "Delete anyway",
            Rc::new(move |this, window, cx| {
                let name = n.clone();
                this.run_op(move |repo| ops::delete_branch(repo, &name, true).map(Report::Done), window, cx);
            }),
            window,
            cx,
        );
    }

    /// `origin/feature/x` → (`origin`, `feature/x`), by the longest remote name that fits.
    fn split_remote(&self, full: &str) -> Option<(String, String)> {
        self.history()?
            .refs
            .remotes
            .keys()
            .filter_map(|r| Some((r.clone(), full.strip_prefix(r.as_str())?.strip_prefix('/')?.to_owned())))
            .max_by_key(|(r, _)| r.len())
    }

    /// Asks, then deletes a branch on its remote (`origin/feature/x`).
    pub(crate) fn delete_remote_branch(&mut self, full: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some((remote_name, branch)) = self.split_remote(&full) else { return };
        self.confirm(
            format!("Delete {full} on the remote?").into(),
            format!("'{branch}' will be deleted on {remote_name} for everyone who uses it. Local branches stay.")
                .into(),
            "Delete",
            Rc::new(move |this, window, cx| {
                let (remote_name, branch) = (remote_name.clone(), branch.clone());
                this.run_net(
                    NetKind::Push,
                    move |repo, cancel| remote::delete_remote_branch(repo, &remote_name, &branch, cancel),
                    window,
                    cx,
                );
            }),
            window,
            cx,
        );
    }

    /// Asks for a tag name and an optional message (which makes it annotated), at commit `target`.
    pub(crate) fn new_tag(&mut self, target: String, window: &mut Window, cx: &mut Context<Self>) {
        let short = target[..target.len().min(8)].to_owned();
        self.prompt(
            format!("New tag at {short}").into(),
            Some("With a message the tag is annotated: it records who made it and when.".into()),
            vec![
                Field { placeholder: "Tag name, e.g. v1.0", value: String::new() },
                Field { placeholder: "Message (optional)", value: String::new() },
            ],
            "Create",
            Rc::new(move |values, this, window, cx| {
                let (target, name, message) = (target.clone(), values[0].clone(), values[1].clone());
                this.run_op(move |repo| ops::create_tag(repo, &name, &target, &message).map(Report::Done), window, cx);
            }),
            window,
            cx,
        );
    }

    pub(crate) fn delete_tag(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let n = name.clone();
        self.confirm(
            format!("Delete tag {name}?").into(),
            "Only the local tag is deleted; a copy pushed to a remote stays there.".into(),
            "Delete",
            Rc::new(move |this, window, cx| {
                let name = n.clone();
                this.run_op(move |repo| ops::delete_tag(repo, &name).map(Report::Done), window, cx);
            }),
            window,
            cx,
        );
    }

    /// Deletes tag `name` on the remote tags are pushed to, after asking; the local tag stays.
    pub(crate) fn delete_remote_tag(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(remote_name) = self.tag_remote() else { return };
        self.confirm(
            format!("Delete tag {name} on {remote_name}?").into(),
            format!("The tag will be deleted on {remote_name} for everyone who uses it. The local tag stays.").into(),
            "Delete",
            Rc::new(move |this, window, cx| {
                let (remote_name, name) = (remote_name.clone(), name.clone());
                this.run_net(
                    NetKind::Push,
                    move |repo, cancel| remote::delete_remote_tag(repo, &remote_name, &name, cancel),
                    window,
                    cx,
                );
            }),
            window,
            cx,
        );
    }

    /// The remote tags are pushed to: `origin`, else the only (first) one.
    pub(crate) fn tag_remote(&self) -> Option<String> {
        let remotes = &self.history()?.refs.remotes;
        remotes.keys().find(|r| r.as_str() == "origin").or(remotes.keys().next()).cloned()
    }

    pub(crate) fn push_tag(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(remote_name) = self.tag_remote() else { return };
        self.run_net(
            NetKind::Push,
            move |repo, cancel| remote::push_tag(repo, &remote_name, &name, cancel),
            window,
            cx,
        );
    }

    /// Clicking a line number of the diff of `path` copies `path:line`; Shift-clicking another
    /// in the same file and column then copies `path:first-last`.
    pub(crate) fn line_number_click(&self, path: &str, cx: &mut Context<Self>) -> crate::details_pane::LineNumberClick {
        let this = cx.entity().downgrade();
        let path = path.to_owned();
        std::rc::Rc::new(move |side, n, shift, window, cx| {
            let path = path.clone();
            let _ = this.update(cx, |this, cx| {
                let anchor = this.line_anchor.clone().filter(|(p, s, _)| shift && *p == path && *s == side);
                let text = match anchor {
                    Some((_, _, a)) => line_reference(&path, a, n),
                    None => {
                        this.line_anchor = Some((path.clone(), side, n));
                        line_reference(&path, n, n)
                    }
                };
                this.copy(text, window, cx);
            });
        })
    }

    pub(crate) fn copy(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        let shown =
            if text.chars().count() > 48 { format!("{}…", text.chars().take(48).collect::<String>()) } else { text };
        window.push_notification(Notification::info(format!("Copied {shown}")).placement(Anchor::BottomRight), cx);
    }
}

/// `path:line`, or `path:first-last` for the lines between `a` and `b` (in either order).
fn line_reference(path: &str, a: u32, b: u32) -> String {
    let (first, last) = (a.min(b), a.max(b));
    if first == last { format!("{path}:{first}") } else { format!("{path}:{first}-{last}") }
}

#[cfg(test)]
mod line_reference_tests {
    use super::line_reference;

    #[test]
    fn one_line_or_a_range() {
        assert_eq!(line_reference("src/a.rs", 61, 61), "src/a.rs:61");
        assert_eq!(line_reference("src/a.rs", 64, 59), "src/a.rs:59-64");
    }
}

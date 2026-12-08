//! The repository's remotes: adding one, editing its name and URL, removing it, copying its URL.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, WindowExt as _};
use gpui_kit::{
    Anchor, AppContext as _, ClipboardItem, Context, Entity, Focusable as _, ParentElement as _, SharedString,
    Styled as _, Window, div, px,
};
use himeko_core::remotes;

use super::{Report, Workspace};

impl Workspace {
    /// The URL of `name`, as git has it.
    fn remote_url(&self, name: &str) -> Option<String> {
        self.history()?.refs.remote_urls.get(name).cloned()
    }

    /// Copies a remote's URL; the note names the remote, not the URL (which may hold a password).
    pub(crate) fn copy_remote_url(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(url) = self.remote_url(&name) else { return };
        cx.write_to_clipboard(ClipboardItem::new_string(url));
        window.push_notification(
            Notification::info(format!("Copied the URL of {name}")).placement(Anchor::BottomRight),
            cx,
        );
    }

    pub(crate) fn add_remote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The first remote is usually origin.
        let first = self.history().is_some_and(|h| h.refs.remotes.is_empty());
        self.remote_dialog(None, if first { "origin" } else { "" }.into(), String::new(), window, cx);
    }

    pub(crate) fn edit_remote(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.remote_url(&name).unwrap_or_default();
        self.remote_dialog(Some(name.clone()), name, url, window, cx);
    }

    /// Asks for a remote's name and URL: a new remote when `editing` is `None`, else a change to
    /// that one.
    fn remote_dialog(
        &mut self,
        editing: Option<String>,
        name: String,
        url: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(history) = self.history() else { return };
        // Names in use, but the one being edited.
        let taken: Vec<String> =
            history.refs.remotes.keys().filter(|n| Some(*n) != editing.as_ref()).cloned().collect();
        let name_input: Entity<InputState> =
            cx.new(|cx| InputState::new(window, cx).placeholder("origin").default_value(name));
        let url_input: Entity<InputState> = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("https://github.com/owner/repo.git or git@github.com:owner/repo.git")
                .default_value(url)
        });
        let workspace = cx.entity().downgrade();
        let focused = Rc::new(Cell::new(false));
        let title: SharedString = match &editing {
            Some(name) => format!("Edit remote {name}").into(),
            None => "Add a remote".into(),
        };
        window.open_dialog(cx, move |dialog, window, cx| {
            if !focused.replace(true) {
                let first = if editing.is_some() { &url_input } else { &name_input };
                first.focus_handle(cx).focus(window, cx);
            }
            let (muted, danger) = (cx.theme().muted_foreground, cx.theme().danger);
            let name_now = name_input.read(cx).value().trim().to_owned();
            let url_now = url_input.read(cx).value().trim().to_owned();
            let problem = remotes::check_name(&name_now, taken.iter())
                .or_else(|| url_now.is_empty().then(|| "Enter the remote's URL".to_owned()));
            let ready = problem.is_none();
            let label = |text: &'static str| div().text_sm().font_weight(gpui_kit::FontWeight::SEMIBOLD).child(text);
            let note = match (&editing, &problem) {
                (_, Some(problem)) if !name_now.is_empty() || !url_now.is_empty() => {
                    div().text_sm().text_color(danger).child(problem.clone())
                }
                (Some(old), None) if *old != name_now => div()
                    .text_sm()
                    .text_color(muted)
                    .child(format!("Its remote branches become {name_now}/…, and the branches tracking them follow.")),
                (None, _) => {
                    div().text_sm().text_color(muted).child("Nothing is fetched yet: Fetch brings its branches.")
                }
                _ => div(),
            };
            let save = {
                let (workspace, editing) = (workspace.clone(), editing.clone());
                let (name, url) = (name_now.clone(), url_now.clone());
                move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut gpui_kit::App| {
                    window.close_dialog(cx);
                    let (editing, name, url) = (editing.clone(), name.clone(), url.clone());
                    workspace
                        .update(cx, |this, cx| {
                            this.run_op(
                                move |repo| match editing {
                                    Some(old) => {
                                        remotes::edit(repo, &old, &name, &url)?;
                                        Ok(Report::Done(format!("Saved remote {name}")))
                                    }
                                    None => {
                                        remotes::add(repo, &name, &url)?;
                                        Ok(Report::Done(format!("Added remote {name}")))
                                    }
                                },
                                window,
                                cx,
                            )
                        })
                        .ok();
                }
            };
            dialog
                .title(title.clone())
                .w(px(560.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(div().flex().flex_col().gap_1().child(label("Name")).child(Input::new(&name_input)))
                        .child(div().flex().flex_col().gap_1().child(label("URL")).child(Input::new(&url_input)))
                        .child(note),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("remote-cancel")
                                .label("Cancel")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("remote-save")
                                .primary()
                                .label(if editing.is_some() { "Save" } else { "Add remote" })
                                .disabled(!ready)
                                .on_click(save),
                        ),
                )
        });
    }

    /// Asks, then removes a remote with its remote branches; local branches stay.
    pub(crate) fn remove_remote(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(history) = self.history() else { return };
        let branches = history.refs.remotes.get(&name).map_or(0, Vec::len);
        let tracking = history
            .refs
            .branches
            .iter()
            .filter(|b| b.upstream.as_deref().is_some_and(|u| u.starts_with(&format!("{name}/"))))
            .count();
        let mut description = match branches {
            0 => "Nothing changes on the server.".to_owned(),
            1 => "Its remote branch is removed from this repository; nothing changes on the server.".to_owned(),
            n => format!("Its {n} remote branches are removed from this repository; nothing changes on the server."),
        };
        if tracking > 0 {
            description.push_str(&format!(
                " {tracking} local branch{} tracking it stay{}, with no upstream.",
                if tracking == 1 { "" } else { "es" },
                if tracking == 1 { "s" } else { "" }
            ));
        }
        self.confirm(
            format!("Remove remote {name}?").into(),
            description.into(),
            "Remove",
            Rc::new(move |this, window, cx| {
                let name = name.clone();
                this.run_op(
                    move |repo| {
                        remotes::remove(repo, &name)?;
                        Ok(Report::Done(format!("Removed remote {name}")))
                    },
                    window,
                    cx,
                );
            }),
            window,
            cx,
        );
    }
}

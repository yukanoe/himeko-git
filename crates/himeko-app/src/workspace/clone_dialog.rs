//! Cloning a repository: a dialog for its URL and where it goes, then `git clone` off the UI
//! thread (cancellable, asking for credentials as fetch does), and the clone opened.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, WindowExt as _};
use gpui_kit::{
    Anchor, AppContext as _, Context, Entity, Focusable as _, ParentElement as _, PathPromptOptions, Styled as _,
    Window, div, px,
};
use himeko_core::clone;
use himeko_core::git::{CANCELLED, Cancel};

use super::Workspace;

/// The folder the last clone went into, offered for the next one.
const LAST_PARENT: &str = "clone_parent";

impl Workspace {
    /// A clone is running (its Cancel stops it).
    pub(crate) fn is_cloning(&self) -> bool {
        self.cloning.is_some()
    }

    pub(crate) fn cancel_clone(&mut self, cx: &mut Context<Self>) {
        if let Some(cancel) = &self.cloning {
            cancel.cancel();
            cx.notify();
        }
    }

    /// Where a clone goes by default: where the last one went, else beside the open repository,
    /// else the home folder.
    fn default_clone_parent(&self) -> PathBuf {
        let last = crate::settings::get(LAST_PARENT).into_iter().next().map(PathBuf::from).filter(|p| p.is_dir());
        last.or_else(|| self.current_path().and_then(|p| p.parent()).map(PathBuf::from))
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("/"))
    }

    /// Asks for a repository URL and the folder to clone it into.
    pub(crate) fn open_clone_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cloning.is_some() {
            return;
        }
        let url: Entity<InputState> = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("https://github.com/owner/repo.git or git@github.com:owner/repo.git")
        });
        let name: Entity<InputState> = cx.new(|cx| InputState::new(window, cx));
        let parent = Rc::new(RefCell::new(self.default_clone_parent()));
        let workspace = cx.entity().downgrade();
        let focused = Rc::new(std::cell::Cell::new(false));
        let shown_name = Rc::new(RefCell::new(String::from("\0")));
        window.open_dialog(cx, move |dialog, window, cx| {
            if !focused.replace(true) {
                url.focus_handle(cx).focus(window, cx);
            }
            let theme = cx.theme();
            let (muted, danger) = (theme.muted_foreground, theme.danger);
            // The folder name: as typed, else what git would call it.
            let url_text = url.read(cx).value().trim().to_owned();
            let derived = clone::folder_name(&url_text);
            let typed = name.read(cx).value().trim().to_owned();
            let folder = if typed.is_empty() { derived.clone() } else { typed };
            // Only when it changes: setting it redraws the dialog, which would set it again.
            if *shown_name.borrow() != derived {
                *shown_name.borrow_mut() = derived.clone();
                let hint = if derived.is_empty() { "folder".to_owned() } else { derived.clone() };
                name.update(cx, |state, cx| state.set_placeholder(hint, window, cx));
            }
            let parent_now = parent.borrow().clone();
            let problem = if url_text.is_empty() { None } else { clone::check_target(&parent_now, &folder) };
            let ready = !url_text.is_empty() && problem.is_none();
            let label = |text: &'static str| div().text_sm().font_weight(gpui_kit::FontWeight::SEMIBOLD).child(text);
            let choose = {
                let parent = parent.clone();
                move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut gpui_kit::App| {
                    let picked = cx.prompt_for_paths(PathPromptOptions {
                        files: false,
                        directories: true,
                        multiple: false,
                        prompt: Some("Choose".into()),
                    });
                    let parent = parent.clone();
                    window
                        .spawn(cx, async move |cx| {
                            if let Ok(Ok(Some(paths))) = picked.await
                                && let Some(path) = paths.into_iter().next()
                            {
                                *parent.borrow_mut() = path;
                                cx.update(|window, _| window.refresh()).ok();
                            }
                        })
                        .detach();
                }
            };
            let start = {
                let (workspace, url_text, folder) = (workspace.clone(), url_text.clone(), folder.clone());
                move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut gpui_kit::App| {
                    window.close_dialog(cx);
                    let (url, parent, name) = (url_text.clone(), parent_now.clone(), folder.clone());
                    workspace.update(cx, |this, cx| this.start_clone(url, parent, name, window, cx)).ok();
                }
            };
            dialog
                .title("Clone a repository")
                .w(px(560.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(div().flex().flex_col().gap_1().child(label("Repository URL")).child(Input::new(&url)))
                        .child(
                            div().flex().flex_col().gap_1().child(label("Clone into")).child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_sm()
                                            .child(parent.borrow().display().to_string()),
                                    )
                                    .child(Button::new("clone-choose").label("Choose…").on_click(choose)),
                            ),
                        )
                        .child(div().flex().flex_col().gap_1().child(label("Folder name")).child(Input::new(&name)))
                        .child(match &problem {
                            Some(problem) => div().text_sm().text_color(danger).child(problem.clone()),
                            None if ready => div()
                                .text_sm()
                                .text_color(muted)
                                .child(format!("Clones into {}", parent.borrow().join(&folder).display())),
                            None => {
                                div().text_sm().text_color(muted).child("Paste the URL of the repository to clone.")
                            }
                        }),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("clone-cancel")
                                .label("Cancel")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(Button::new("clone-start").primary().label("Clone").disabled(!ready).on_click(start)),
                )
        });
    }

    /// Runs `git clone`, then opens the clone; reports a failure or a cancel.
    fn start_clone(&mut self, url: String, parent: PathBuf, name: String, window: &mut Window, cx: &mut Context<Self>) {
        crate::settings::set(LAST_PARENT, &[parent.display().to_string()]);
        let cancel = Cancel::with_prompts();
        self.cloning = Some(cancel.clone());
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result =
                cx.background_executor().spawn(async move { clone::clone(&url, &parent, &name, &cancel) }).await;
            this.update_in(cx, |this, window, cx| {
                this.cloning = None;
                let note = match result {
                    Ok(path) => {
                        let note = Notification::info(format!("Cloned into {}", path.display()));
                        this.open(path, cx);
                        note
                    }
                    Err(e) if e.to_string() == CANCELLED => Notification::warning("Clone cancelled"),
                    Err(e) => Notification::error(format!("{e:#}")),
                };
                window.push_notification(note.placement(Anchor::BottomRight), cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

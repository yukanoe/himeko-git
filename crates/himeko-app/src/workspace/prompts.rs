//! Git's and ssh's questions during fetch, pull and push (a password, a key's passphrase, whether
//! to trust a host), asked in a dialog. `himeko_core::askpass` brings them here.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc as sync_mpsc;

use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Context, Entity, Focusable as _, ParentElement as _, SharedString, Styled as _, Window, div,
    px,
};
use himeko_core::askpass::{self, Kind, Question};

use super::Workspace;

/// Where an answer goes back to the waiting git; `None` declines.
type Reply = sync_mpsc::Sender<Option<String>>;

impl Workspace {
    /// Makes this window answer git's and ssh's questions from now on.
    pub(super) fn answer_git_questions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(program) = std::env::current_exe() else { return };
        let (questions, mut incoming) = mpsc::unbounded::<(Question, Reply)>();
        // Called on the askpass server's thread: wait there for the dialog's answer. A closed
        // window drops the reply, which declines.
        askpass::install(program, move |question| {
            let (reply, answer) = sync_mpsc::channel();
            questions.unbounded_send((question, reply)).ok()?;
            answer.recv().ok().flatten()
        });
        cx.spawn_in(window, async move |this, cx| {
            while let Some((question, reply)) = incoming.next().await {
                if this.update_in(cx, |this, window, cx| this.ask_git_question(question, reply, window, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn ask_git_question(&mut self, question: Question, reply: Reply, window: &mut Window, cx: &mut Context<Self>) {
        // Answered once: by OK or Cancel, else (Escape, the dialog closed) by dropping it.
        let reply = Rc::new(RefCell::new(Some(reply)));
        let send = move |answer: Option<String>| {
            if let Some(reply) = reply.borrow_mut().take() {
                let _ = reply.send(answer);
            }
        };
        let send: Rc<dyn Fn(Option<String>)> = Rc::new(send);
        let input: Option<Entity<InputState>> = (question.kind != Kind::Confirm)
            .then(|| cx.new(|cx| InputState::new(window, cx).masked(question.kind == Kind::Secret)));
        let lower = question.prompt.to_lowercase();
        let (title, ok_label): (SharedString, SharedString) = match question.kind {
            Kind::Confirm => ("Unknown host".into(), "Connect".into()),
            Kind::Text => ("User name".into(), "OK".into()),
            Kind::Secret if lower.contains("passphrase") => ("Passphrase".into(), "OK".into()),
            Kind::Secret => ("Password".into(), "OK".into()),
        };
        // What the dialog answers when confirmed: the text typed, or "yes" for a host.
        let value = {
            let input = input.clone();
            move |cx: &App| match &input {
                Some(input) => input.read(cx).value().to_string(),
                None => "yes".to_owned(),
            }
        };
        let value: Rc<dyn Fn(&App) -> String> = Rc::new(value);
        let lines: Vec<SharedString> = question.prompt.lines().map(|l| SharedString::from(l.to_owned())).collect();
        let secret = question.kind == Kind::Secret;
        let focused = Rc::new(std::cell::Cell::new(false));
        window.open_dialog(cx, move |dialog, window, cx| {
            if let Some(input) = &input
                && !focused.replace(true)
            {
                input.focus_handle(cx).focus(window, cx);
            }
            let muted = cx.theme().muted_foreground;
            let (on_ok, on_close, on_cancel, on_confirm) = (send.clone(), send.clone(), send.clone(), send.clone());
            let (value_ok, value_confirm) = (value.clone(), value.clone());
            dialog
                .title(title.clone())
                .w(px(480.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_0p5()
                                .text_sm()
                                .text_color(muted)
                                .children(lines.iter().map(|l| div().child(l.clone()))),
                        )
                        .when_some(input.as_ref(), |d, input| {
                            d.child(Input::new(input).when(secret, |i| i.mask_toggle()))
                        }),
                )
                .on_ok(move |_, _, cx| {
                    on_ok(Some(value_ok(cx)));
                    true
                })
                .on_close(move |_, _, _| on_close(None))
                .footer(
                    DialogFooter::new()
                        .child(Button::new("cancel").label("Cancel").on_click(move |_, window, cx| {
                            on_cancel(None);
                            window.close_dialog(cx);
                        }))
                        .child(Button::new("ok").primary().label(ok_label.clone()).on_click(move |_, window, cx| {
                            on_confirm(Some(value_confirm(cx)));
                            window.close_dialog(cx);
                        })),
                )
        });
    }
}

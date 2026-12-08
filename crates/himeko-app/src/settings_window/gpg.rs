//! Settings › Git › Commit signing, for GPG: whether GnuPG is installed, the signing keys, making
//! one, and copying its public key for GitHub or GitLab.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, WindowExt as _};
use gpui_kit::{
    Anchor, App, AppContext as _, ClipboardItem, Context, Entity, Focusable as _, IntoElement as _, ParentElement as _,
    SharedString, Styled as _, Window, div, px,
};
use himeko_core::git;

use super::{Item, SettingsWindow, row};
use crate::git_settings::{GPG_FORMAT, GPG_SIGN, GitInfo, SIGNING_KEY, is_signing_key};

const GNUPG_DOWNLOAD: &str = "https://gnupg.org/download/";
const GITHUB_GPG_KEYS: &str = "https://github.com/settings/gpg/new";

/// The GnuPG row: what is installed, and a menu of its keys.
pub(super) fn gnupg_row(ui: &SettingsWindow, info: &GitInfo) -> Item {
    let this = ui.this.clone();
    let Some(gpg) = &info.gpg else {
        let install = if cfg!(target_os = "macos") {
            "Not found. Install it with Homebrew (brew install gnupg pinentry-mac) or GPG Suite, then check again."
        } else if cfg!(windows) {
            "Not found. Install Gpg4win (winget install GnuPG.Gpg4win), then check again."
        } else {
            "Not found. Install GnuPG (gnupg) from your package manager, then check again."
        };
        return row(
            IconName::KeyRound,
            "GnuPG",
            SharedString::from(install),
            div()
                .flex()
                .gap_2()
                .child(Button::new("gpg-download").label("Get GnuPG").on_click(|_, _, cx| cx.open_url(GNUPG_DOWNLOAD)))
                .child(Button::new("gpg-recheck").label("Check again").on_click(move |_, window, cx| {
                    let _ = this.update(cx, |this, cx| this.load_git(window, cx));
                }))
                .into_any_element(),
        );
    };
    let keys = match info.gpg_keys.len() {
        0 => "no signing key yet".to_owned(),
        1 => "1 signing key".to_owned(),
        n => format!("{n} signing keys"),
    };
    let mut text = format!("gpg {} ({}), {keys}.", gpg.version, gpg.path.display());
    if !info.gpg_asks {
        text.push_str(
            " A key with a passphrase cannot be used from the app yet: install pinentry-mac and set it as \
             pinentry-program in ~/.gnupg/gpg-agent.conf.",
        );
    }
    let entries: Vec<(String, SharedString, bool)> = info
        .gpg_keys
        .iter()
        .map(|k| {
            let short = &k.fingerprint[k.fingerprint.len().saturating_sub(16)..];
            (
                k.fingerprint.clone(),
                SharedString::from(format!("{}  {short}", k.user_id)),
                is_signing_key(k, &info.signing_key),
            )
        })
        .collect();
    let has_key = !info.signing_key.trim().is_empty();
    let control = Button::new("gpg-keys")
        .label("Keys")
        .dropdown_caret(true)
        .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
            for (fingerprint, label, on) in &entries {
                let (this, fingerprint) = (this.clone(), fingerprint.clone());
                menu = menu.item(PopupMenuItem::new(label.clone()).checked(*on).on_click(move |_, window, cx| {
                    let _ = this.update(cx, |this, cx| this.use_key(fingerprint.clone(), false, window, cx));
                }));
            }
            if !entries.is_empty() {
                menu = menu.separator();
            }
            let (create, copy) = (this.clone(), this.clone());
            menu.item(PopupMenuItem::new("Create a key…").on_click(move |_, window, cx| {
                let _ = create.update(cx, |this, cx| this.create_key_dialog(window, cx));
            }))
            .item(PopupMenuItem::new("Copy public key").disabled(!has_key).on_click(
                move |_, window, cx| {
                    let _ = copy.update(cx, |this, cx| this.copy_public_key(window, cx));
                },
            ))
        })
        .into_any_element();
    row(IconName::KeyRound, "GnuPG", SharedString::from(text), control)
}

impl SettingsWindow {
    /// Signs with `fingerprint` from now on; `sign_commits` also turns signing on, with GPG.
    fn use_key(&mut self, fingerprint: String, sign_commits: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut result = git::set_global_config(SIGNING_KEY, Some(&fingerprint));
        if sign_commits && result.is_ok() {
            result =
                git::set_global_config(GPG_FORMAT, None).and_then(|()| git::set_global_config(GPG_SIGN, Some("true")));
        }
        match result {
            Ok(()) => {
                if let Some(info) = self.git.as_mut() {
                    info.signing_key = fingerprint.clone();
                    if sign_commits {
                        info.gpg_format = None;
                        info.gpg_sign = true;
                    }
                }
                self.signing_key.update(cx, |s, cx| s.set_value(fingerprint, window, cx));
                self.git_error = None;
            }
            Err(e) => self.git_error = Some(format!("Cannot set the signing key: {e:#}").into()),
        }
        cx.notify();
    }

    /// Copies the armored public key of the signing key.
    fn copy_public_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(info) = &self.git else { return };
        let (Some(gpg), key) = (info.gpg.clone(), info.signing_key.trim().to_owned()) else { return };
        let note = match gpg.public_key(&key) {
            Ok(armored) => {
                cx.write_to_clipboard(ClipboardItem::new_string(armored));
                Notification::info("Copied the public key: add it to GitHub or GitLab under GPG keys")
            }
            Err(e) => Notification::error(format!("{e:#}")),
        };
        window.push_notification(note.placement(Anchor::BottomRight), cx);
    }

    /// Asks for the name, email and passphrase of a new key, and makes it.
    fn create_key_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(info) = &self.git else { return };
        let asks = info.gpg_asks;
        let name: Entity<InputState> =
            cx.new(|cx| InputState::new(window, cx).placeholder("Your Name").default_value(info.user_name.clone()));
        let email: Entity<InputState> = cx.new(|cx| {
            InputState::new(window, cx).placeholder("you@example.com").default_value(info.user_email.clone())
        });
        let passphrase: Entity<InputState> = cx.new(|cx| InputState::new(window, cx).masked(true));
        let sign = Rc::new(Cell::new(true));
        let focused = Rc::new(Cell::new(false));
        let this = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, window, cx| {
            if !focused.replace(true) {
                passphrase.focus_handle(cx).focus(window, cx);
            }
            let muted = cx.theme().muted_foreground;
            let name_now = name.read(cx).value().trim().to_owned();
            let email_now = email.read(cx).value().trim().to_owned();
            let pass_now = passphrase.read(cx).value().to_string();
            let ready = !name_now.is_empty() && email_now.contains('@');
            let label = |text: &'static str| div().text_sm().font_weight(gpui_kit::FontWeight::SEMIBOLD).child(text);
            let pass_note = if !asks && !pass_now.is_empty() {
                "gpg here cannot ask for it when signing: set up pinentry-mac first, or leave it empty."
            } else {
                "Optional. Asked when you sign (once per session); without one, anyone with your files can sign as you."
            };
            let create = {
                let (this, sign) = (this.clone(), sign.clone());
                let (name, email, pass) = (name_now.clone(), email_now.clone(), pass_now.clone());
                move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut App| {
                    window.close_dialog(cx);
                    let (name, email, pass, sign) = (name.clone(), email.clone(), pass.clone(), sign.get());
                    let _ = this.update(cx, |this, cx| this.create_key(name, email, pass, sign, window, cx));
                }
            };
            dialog
                .title("Create a GPG key")
                .w(px(520.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(div().text_sm().text_color(muted).child(
                            "An Ed25519 key that signs and does not expire, kept in your GnuPG keyring. Its name and \
                             email should be those of your commits.",
                        ))
                        .child(div().flex().flex_col().gap_1().child(label("Name")).child(Input::new(&name)))
                        .child(div().flex().flex_col().gap_1().child(label("Email")).child(Input::new(&email)))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(label("Passphrase"))
                                .child(Input::new(&passphrase).mask_toggle())
                                .child(div().text_sm().text_color(muted).child(pass_note)),
                        )
                        .child(
                            Checkbox::new("gpg-sign-with")
                                .label("Sign my commits with it")
                                .checked(sign.get())
                                .on_click({
                                    let sign = sign.clone();
                                    move |on, window, _| {
                                        sign.set(*on);
                                        window.refresh();
                                    }
                                }),
                        ),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("gpg-cancel").label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("gpg-create").primary().label("Create key").disabled(!ready).on_click(create),
                        ),
                )
        });
    }

    /// Makes the key off the UI thread, uses it, then shows how to add it to GitHub.
    fn create_key(
        &mut self,
        name: String,
        email: String,
        passphrase: String,
        sign: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(gpg) = self.git.as_ref().and_then(|i| i.gpg.clone()) else { return };
        cx.spawn_in(window, async move |this, cx| {
            let made = cx
                .background_executor()
                .spawn(async move {
                    let fingerprint = gpg.generate(&name, &email, &passphrase)?;
                    let keys = gpg.signing_keys().unwrap_or_default();
                    anyhow::Ok((fingerprint, keys))
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| match made {
                Ok((fingerprint, keys)) => {
                    if let Some(info) = this.git.as_mut() {
                        info.gpg_keys = keys;
                    }
                    this.use_key(fingerprint.clone(), sign, window, cx);
                    this.key_created(fingerprint, sign, window, cx);
                }
                Err(e) => {
                    let note =
                        Notification::error(format!("Cannot create the key: {e:#}")).placement(Anchor::BottomRight);
                    window.push_notification(note, cx);
                }
            });
        })
        .detach();
    }

    /// Tells where the new key goes next: its public key on GitHub or GitLab.
    fn key_created(&mut self, fingerprint: String, signs: bool, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, cx| {
            let muted = cx.theme().muted_foreground;
            let copy = {
                let this = this.clone();
                move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut App| {
                    let _ = this.update(cx, |this, cx| this.copy_public_key(window, cx));
                }
            };
            dialog
                .title("Key created")
                .w(px(520.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(div().text_sm().font_family("monospace").child(fingerprint.clone()))
                        .child(div().text_sm().text_color(muted).child(if signs {
                            "Git now signs your commits with it."
                        } else {
                            "It is now your signing key (signing is still off)."
                        }))
                        .child(div().text_sm().text_color(muted).child(
                            "For commits to show as Verified, copy its public key and add it to GitHub (Settings › SSH \
                             and GPG keys) or GitLab (Preferences › GPG Keys).",
                        )),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("gpg-github")
                                .label("Open GitHub")
                                .on_click(|_, _, cx| cx.open_url(GITHUB_GPG_KEYS)),
                        )
                        .child(Button::new("gpg-copy").label("Copy public key").on_click(copy))
                        .child(
                            Button::new("gpg-done")
                                .primary()
                                .label("Done")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        ),
                )
        });
    }
}

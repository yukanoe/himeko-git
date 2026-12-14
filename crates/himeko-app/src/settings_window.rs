//! The Settings window (Cmd+, or the toolbar's Settings button), laid out like a settings app: a
//! list of pages with a search box at the left, the chosen page's settings at the right. Each
//! setting is a card: icon, title, a line of explanation, and its control. A change applies to
//! every window and is saved at once.
//!
//! A new setting is one more [`Item::Row`] in [`items`]; a new page one more entry in [`PAGES`].

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, TitleBar};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, Focusable as _, FontWeight,
    Global, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, TitlebarOptions, WeakEntity, Window, WindowBounds,
    WindowOptions, div, px, size,
};

use crate::appearance::{Accent, Appearance, DarkStyle, ScrollBars, WindowMaterial};
use crate::commit_list::Columns;
use crate::git_settings::{
    self, AUTOCRLF, AUTOCRLF_CHOICES, GPG_FORMAT, GPG_FORMAT_CHOICES, GPG_SIGN, GitInfo, SIGNING_KEY, USER_EMAIL,
    USER_NAME,
};
use crate::prefs::{self, AUTO_FETCH_CHOICES, GRAPH_LANE_CHOICES, Prefs};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    General,
    Git,
    Appearance,
    Layout,
    Performance,
    Advanced,
    About,
}

const PAGES: [(Page, IconName, &str); 7] = [
    (Page::General, IconName::Settings, "General"),
    (Page::Git, IconName::GitBranch, "Git"),
    (Page::Appearance, IconName::Palette, "Appearance"),
    (Page::Layout, IconName::LayoutDashboard, "Layout"),
    (Page::Performance, IconName::Gauge, "Performance"),
    (Page::Advanced, IconName::TriangleAlert, "Advanced"),
    (Page::About, IconName::Info, "About"),
];

/// The app's website (Settings › About), as the README links it.
const WEBSITE: &str = "https://himekogit.yukanoe.org";

mod about_card;
mod gpg;

fn page_name(page: Page) -> &'static str {
    PAGES.iter().find(|p| p.0 == page).map(|p| p.2).unwrap_or_default()
}

/// What a page shows, in order.
enum Item {
    /// A heading over the cards after it.
    Section(&'static str),
    /// A warning over a page's settings.
    Warning(&'static str),
    Row(Row),
}

struct Row {
    icon: IconName,
    title: &'static str,
    description: Option<SharedString>,
    control: AnyElement,
}

fn row(icon: IconName, title: &'static str, description: impl Into<Option<SharedString>>, control: AnyElement) -> Item {
    Item::Row(Row { icon, title, description: description.into(), control })
}

/// Every setting of `page`, with its control showing the current choice.
fn items(page: Page, p: Prefs, ui: &SettingsWindow, cx: &App) -> Vec<Item> {
    let ring = cx.theme().foreground;
    let wash = &ui.wash;
    match page {
        Page::Git => git_items(ui, cx),
        Page::General => vec![
            Item::Section("Remotes"),
            row(
                IconName::CloudDownload,
                "Fetch automatically",
                SharedString::from("Fetches the open repository in the background, while nothing else runs."),
                dropdown(
                    "auto-fetch",
                    AUTO_FETCH_CHOICES.map(|(minutes, label)| (label, minutes == p.auto_fetch_minutes)),
                    |ix, p| p.auto_fetch_minutes = AUTO_FETCH_CHOICES[ix].0,
                ),
            ),
        ],
        Page::Appearance => vec![
            row(
                IconName::SunMoon,
                "Theme",
                SharedString::from("System follows the OS between light and dark."),
                dropdown(
                    "theme",
                    Appearance::ALL.iter().map(|&a| (a.label(), a == p.appearance)),
                    |ix, p| p.appearance = Appearance::ALL[ix],
                ),
            ),
            row(
                IconName::AppWindow,
                "Window material",
                SharedString::from(if crate::chrome::translucency_supported() {
                    "Translucent: the desktop shows through the frame, blurred. Solid: no transparency."
                } else {
                    "Translucent needs macOS or Windows 11; this system shows Solid."
                }),
                dropdown(
                    "window-material",
                    WindowMaterial::ALL.iter().map(|&m| (m.label(), m == p.window_material)),
                    |ix, p| p.window_material = WindowMaterial::ALL[ix],
                ),
            ),
            row(
                IconName::Sparkles,
                "Surface wash",
                SharedString::from(
                    "How strongly the app's own colour covers the material. At the far left the desktop shows most and text can be harder to read.",
                ),
                div()
                    .w(px(220.))
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().flex_1().child(Slider::new(wash).disabled(!crate::chrome::see_through(cx))))
                    .child(div().w(px(28.)).text_sm().text_right().child(p.surface_wash.to_string()))
                    .into_any_element(),
            ),
            row(
                IconName::PaintBucket,
                "Background colour",
                SharedString::from("A light tint over the title bar, the sidebar and the lists beside the history."),
                {
                    // A colour of one's own: shown ringed while it is not one of the swatches.
                    let own = p.background_tint.is_some_and(|c| !crate::backdrop::TINTS.iter().any(|t| t.1 == c));
                    div()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap_1p5()
                        .child(swatches(
                            "background-tint",
                            std::iter::once(("Default", None, p.background_tint.is_none())).chain(
                                crate::backdrop::TINTS
                                    .iter()
                                    .map(|&(name, rgb)| (name, Some(gpui_kit::rgb(rgb).into()), p.background_tint == Some(rgb))),
                            ),
                            |ix, p| p.background_tint = ix.checked_sub(1).map(|i| crate::backdrop::TINTS[i].1),
                            ring,
                        ))
                        .child(
                            div()
                                .p(px(2.))
                                .rounded(px(6.))
                                .border_2()
                                .border_color(if own { ring } else { gpui_kit::transparent_black() })
                                .child(
                                    ColorPicker::new(&ui.tint)
                                        .small()
                                        // The colour itself once it is one's own; the palette icon until then.
                                        .when(!own, |picker| picker.icon(IconName::Palette))
                                        .accessibility_label("Background colour of your own")
                                        .anchor(Anchor::TopRight),
                                ),
                        )
                        .into_any_element()
                },
            ),
            picture_row(cx),
        ]
        .into_iter()
        .chain(crate::backdrop::picture(cx).is_some().then(|| {
            [
                row(
                    IconName::Sparkles,
                    "Picture visibility",
                    SharedString::from("How much of the picture shows in the frame; text stays easier to read when it is low."),
                    dropdown(
                        "picture-opacity",
                        crate::backdrop::OPACITY_CHOICES.iter().map(|&(v, label)| (label, v == p.picture_opacity)),
                        |ix, p| p.picture_opacity = crate::backdrop::OPACITY_CHOICES[ix].0,
                    ),
                ),
                row(
                    IconName::Image,
                    "Picture blur",
                    SharedString::from("Softens the picture, so text over it reads more easily. Changing it reads the picture again."),
                    dropdown(
                        "picture-blur",
                        crate::backdrop::BLUR_CHOICES
                            .iter()
                            .enumerate()
                            .map(|(ix, &(label, _))| (label, ix == p.picture_blur as usize)),
                        |ix, p| p.picture_blur = ix as u8,
                    ),
                ),
            ]
        }).into_iter().flatten())
        .chain(crate::backdrop::active(cx).then(|| {
            row(
                IconName::LayoutDashboard,
                "Card cover",
                SharedString::from(
                    "How much the history, the diffs and the local changes cover the colour and the picture. 100 is solid.",
                ),
                div()
                    .w(px(220.))
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().flex_1().child(Slider::new(&ui.cover)))
                    .child(div().w(px(28.)).text_sm().text_right().child(p.card_cover.to_string()))
                    .into_any_element(),
            )
        }))
        .chain([
            row(
                IconName::Moon,
                "Dark style",
                SharedString::from(
                    "The tone of the dark theme: Graphite is a soft grey, Black the deepest, Slate and Ocean lean blue.",
                ),
                swatches(
                    "dark-style",
                    DarkStyle::ALL.iter().map(|&d| (d.label(), Some(d.sample()), d == p.dark_style)),
                    |ix, p| p.dark_style = DarkStyle::ALL[ix],
                    ring,
                ),
            ),
            row(
                IconName::Brush,
                "Accent colour",
                SharedString::from("Buttons, switches, the selection and focus rings. Mono is the theme's own white or black."),
                swatches(
                    "accent",
                    Accent::ALL.iter().map(|&a| (a.label(), a.color(), a == p.accent)),
                    |ix, p| p.accent = Accent::ALL[ix],
                    ring,
                ),
            ),
            row(
                IconName::ChevronsUpDown,
                "Show scroll bars",
                None,
                dropdown(
                    "scroll-bars",
                    ScrollBars::ALL.iter().map(|&s| (s.label(), s == p.scroll_bars)),
                    |ix, p| p.scroll_bars = ScrollBars::ALL[ix],
                ),
            ),
            row(
                IconName::CircleUser,
                "Author pictures",
                SharedString::from(
                    "In repositories with a remote on GitHub, show authors' pictures instead of their initials: \
                     from GitHub (it receives the e-mail address, and finds the account that has it), else from \
                     Gravatar (it receives an MD5 hash of the e-mail address), else from the GitHub account named like the author, which may belong to \
                     someone else for a common name. Elsewhere nothing is downloaded.",
                ),
                switch("avatars", p.avatars, |on, p| p.avatars = on),
            ),
            row(
                IconName::Rows3,
                "Alternating row colors",
                SharedString::from("Every other row of the history and the file lists is lightly shaded."),
                switch("striped-rows", p.striped_rows, |on, p| p.striped_rows = on),
            ),
            row(
                IconName::CalendarClock,
                "Dates in the history",
                SharedString::from(format!(
                    "Example: {}",
                    if p.relative_dates { "3 h ago" } else { "2026-12-03 14:05" }
                )),
                dropdown(
                    "dates",
                    [("Relative", p.relative_dates), ("Exact", !p.relative_dates)],
                    |ix, p| p.relative_dates = ix == 0,
                ),
            ),
        ])
        .collect(),
        Page::Layout => vec![
            row(
                IconName::Minimize2,
                "Compact window",
                SharedString::from("Lower rows in the lists and a toolbar of icons only. Text keeps its size."),
                switch("compact", p.compact, |on, p| p.compact = on),
            ),
            row(
                IconName::GitBranch,
                "Graph lanes",
                SharedString::from(
                    "How wide the history's graph gets. Branches past the last lane are drawn in it, as hollow circles.",
                ),
                dropdown(
                    "graph-lanes",
                    GRAPH_LANE_CHOICES.iter().map(|&n| (lanes_label(n), n == p.graph_lanes)),
                    |ix, p| p.graph_lanes = GRAPH_LANE_CHOICES[ix],
                ),
            ),
            row(
                IconName::PanelLeft,
                "Repository list",
                SharedString::from("A column of the opened repositories at the left. Without it, switch from the branch box in the toolbar."),
                switch("repo-list", p.repo_list, |on, p| p.repo_list = on),
            ),
            row(
                IconName::Tag,
                "Tags",
                SharedString::from("Tag badges on the history's rows, and the Tags list in the sidebar."),
                switch("show-tags", p.show_tags, |on, p| p.show_tags = on),
            ),
            row(
                IconName::GitBranch,
                "Local branch labels",
                SharedString::from("Local branch badges on the history's rows. The checked-out branch always shows."),
                switch("show-local-labels", p.show_local_labels, |on, p| p.show_local_labels = on),
            ),
            row(
                IconName::Cloud,
                "Remote branch labels",
                SharedString::from("Remote branch badges (origin/…) on the history's rows."),
                switch("show-remote-labels", p.show_remote_labels, |on, p| p.show_remote_labels = on),
            ),
            row(
                IconName::Archive,
                "Stashes",
                SharedString::from("The Stashes list in the sidebar."),
                switch("show-stashes", p.show_stashes, |on, p| p.show_stashes = on),
            ),
            row(
                IconName::Columns3,
                "History columns",
                SharedString::from("Drag the edges in the history's header to resize the author and date columns."),
                Button::new("reset-columns")
                    .label("Reset widths")
                    .disabled(p.columns == Columns::DEFAULT)
                    .on_click(|_, _, cx| prefs::update(cx, |p| p.columns = Columns::DEFAULT))
                    .into_any_element(),
            ),
        ],
        Page::Performance => vec![
            Item::Section("Diffs"),
            row(
                IconName::Palette,
                "Syntax colors",
                SharedString::from(
                    "Color code in diffs by its language. Off, diffs show plain text with only the added and removed \
                     lines marked.",
                ),
                switch("syntax-colors", p.syntax_colors, |on, p| p.syntax_colors = on),
            ),
            row(
                IconName::FileCode,
                "Full TypeScript highlighting",
                SharedString::from(
                    "Color .ts and .tsx diffs with TypeScript's own syntax. Off, they are colored as JavaScript, \
                     which looks nearly the same.",
                ),
                Switch::new("full-typescript")
                    .checked(p.full_typescript && p.syntax_colors)
                    .disabled(!p.syntax_colors)
                    .on_click(|on, _, cx| prefs::update(cx, |p| p.full_typescript = *on))
                    .into_any_element(),
            ),
            row(
                IconName::FileDiff,
                "Color from the whole file",
                SharedString::from(
                    "Read both versions of a changed file to color each line as part of it, so a change inside a \
                     comment, a <script> or a PHP file without <?php in view is colored right. Off, lines are colored \
                     from the diff alone, which opens long files a little faster.",
                ),
                Switch::new("whole-file-colors")
                    .checked(p.whole_file_colors && p.syntax_colors)
                    .disabled(!p.syntax_colors)
                    .on_click(|on, _, cx| prefs::update(cx, |p| p.whole_file_colors = *on))
                    .into_any_element(),
            ),
        ],
        Page::Advanced => vec![
            Item::Warning(
                "These can remove commits from a remote or rewrite your own. Each still asks you to confirm, every time, \
                 with the commits concerned listed. Turn them on only if you know what they do.",
            ),
            Item::Section("Push"),
            row(
                IconName::ArrowUpFromLine,
                "Allow force push",
                SharedString::from(
                    "When a push is rejected because the remote has commits this branch lacks, offer to replace them \
                     (git push --force-with-lease: refused if the remote moved since it was fetched).",
                ),
                switch("force-push", p.allow_force_push, |on, p| p.allow_force_push = on),
            ),
            row(
                IconName::ShieldAlert,
                "Force push to the default branch",
                SharedString::from(
                    "Also offer it on the repository's default branch (main, master…). Off, force pushing there is always refused.",
                ),
                Switch::new("force-push-default")
                    .checked(p.allow_force_push_default && p.allow_force_push)
                    .disabled(!p.allow_force_push)
                    .on_click(|on, _, cx| prefs::update(cx, |p| p.allow_force_push_default = *on))
                    .into_any_element(),
            ),
            Item::Section("Pull"),
            row(
                IconName::ArrowDownToLine,
                "Allow pull with rebase",
                SharedString::from(
                    "When a pull cannot fast-forward, offer to replay this branch's own commits on top of the remote's \
                     (git pull --rebase). They get new ids; a conflict stops the rebase partway.",
                ),
                switch("pull-rebase", p.allow_pull_rebase, |on, p| p.allow_pull_rebase = on),
            ),
            Item::Section("Rebase"),
            row(
                IconName::GitBranch,
                "Allow rebase",
                SharedString::from(
                    "Offer \"Rebase onto…\" in the menus of branches and commits: the current branch's own commits are \
                     replayed on top of another one, as new commits. Commits already pushed must be confirmed.",
                ),
                switch("rebase", p.allow_rebase, |on, p| p.allow_rebase = on),
            ),
            row(
                IconName::ShieldAlert,
                "Rebase the default branch",
                SharedString::from(
                    "Also offer it while the repository's default branch (main, master…) is checked out. Off, its history is never rewritten.",
                ),
                Switch::new("rebase-default")
                    .checked(p.allow_rebase_default && p.allow_rebase)
                    .disabled(!p.allow_rebase)
                    .on_click(|on, _, cx| prefs::update(cx, |p| p.allow_rebase_default = *on))
                    .into_any_element(),
            ),
        ],
        Page::About => {
            let file = crate::settings::file();
            vec![
                row(
                    IconName::Info,
                    "HimekoGit",
                    SharedString::from(format!("Version {}", crate::updater::version())),
                    div().into_any_element(),
                ),
                row(
                    IconName::Globe,
                    "Website",
                    SharedString::from(WEBSITE.trim_start_matches("https://")),
                    Button::new("open-website")
                        .label("Open website")
                        .on_click(|_, _, cx| cx.open_url(WEBSITE))
                        .into_any_element(),
                ),
                updates_row(p),
                row(
                    IconName::CloudDownload,
                    "Download updates automatically",
                    SharedString::from(
                        "Looks for a newer release a little after the app starts and every 4 hours, and downloads it in the background; the Update button in the title bar then restarts into it. Off, a newer release is only told here.",
                    ),
                    switch("auto-update", p.auto_update, |on, p| p.auto_update = on),
                ),
                row(
                    IconName::FolderOpen,
                    "Settings file",
                    file.as_ref().map(|f| SharedString::from(f.display().to_string())),
                    Button::new("reveal-settings")
                        .label(if cfg!(target_os = "macos") { "Show in Finder" } else { "Show in folder" })
                        .disabled(file.is_none())
                        .on_click(move |_, _, cx| {
                            if let Some(f) = &file {
                                // Not written yet: show the folder it will be in.
                                let shown = if f.exists() { f.as_path() } else { f.parent().unwrap_or(f) };
                                cx.reveal_path(shown);
                            }
                        })
                        .into_any_element(),
                ),
            ]
        }
    }
}

/// The Git page: the git executable, then the user's global git configuration.
fn git_items(ui: &SettingsWindow, cx: &App) -> Vec<Item> {
    let Some(info) = &ui.git else {
        return vec![row(IconName::GitBranch, "Git", SharedString::from("Looking for git…"), div().into_any_element())];
    };
    let this = ui.this.clone();
    let chosen = git_settings::chosen().filter(|c| info.instances.iter().any(|i| &i.path == c));
    let mut instances: Vec<(SharedString, bool, Option<std::path::PathBuf>)> =
        vec![(info.automatic_label().into(), chosen.is_none(), None)];
    instances.extend(
        info.instances.iter().map(|i| (i.label().into(), chosen.as_ref() == Some(&i.path), Some(i.path.clone()))),
    );
    let from_env = himeko_core::git::git_path_from_env();
    let mut items = vec![row(
        IconName::Terminal,
        "Git instance",
        SharedString::from(if from_env {
            "Set by the HIMEKO_GIT environment variable, which wins over this choice."
        } else {
            "Runs every git command. Automatic takes the first git on PATH."
        }),
        menu_button(
            "git-instance",
            instances.iter().map(|(label, on, _)| (label.clone(), *on)).collect(),
            move |ix, _, cx| {
                git_settings::choose(instances[ix].2.clone());
                cx.refresh_windows();
            },
        ),
    )];
    if cfg!(windows) {
        let in_windows = git_settings::wsl_in_windows();
        items.push(row(
            IconName::Terminal,
            "Repositories in WSL",
            SharedString::from(
                "In WSL 2: the distribution's own git, fast, signing in as agents and the WSL terminal do. \
                 In Windows: the git instance above, as other Windows apps do (slow over the WSL file share; \
                 each repository needs safe.directory).",
            ),
            menu_button(
                "wsl-git",
                vec![("In WSL 2".into(), !in_windows), ("In Windows".into(), in_windows)],
                move |ix, _, cx| {
                    git_settings::set_wsl_in_windows(ix == 1);
                    cx.refresh_windows();
                },
            ),
        ));
    }
    items.extend([
        Item::Section("Global user information"),
        row(
            IconName::User,
            "Name",
            SharedString::from("The author of your commits, where a repository does not set its own (user.name)."),
            div().w(px(280.)).child(Input::new(&ui.user_name)).into_any_element(),
        ),
        row(
            IconName::Mail,
            "Email",
            SharedString::from("user.email, in ~/.gitconfig."),
            div().w(px(280.)).child(Input::new(&ui.user_email)).into_any_element(),
        ),
        Item::Section("Line endings"),
        row(
            IconName::CornerDownLeft,
            "Convert line endings",
            SharedString::from(
                "core.autocrlf for every repository. true suits Windows, input macOS and Linux; a repository's .gitattributes wins.",
            ),
            menu_button(
                "autocrlf",
                AUTOCRLF_CHOICES
                    .iter()
                    .map(|(value, label)| (SharedString::from(*label), info.autocrlf.as_deref() == *value))
                    .collect(),
                {
                    let this = this.clone();
                    move |ix, _, cx| {
                        let _ = this.update(cx, |this, cx| this.set_autocrlf(AUTOCRLF_CHOICES[ix].0, cx));
                    }
                },
            ),
        ),
        Item::Section("Commit signing"),
        row(
            IconName::BadgeCheck,
            "Sign commits",
            SharedString::from(
                "commit.gpgsign: every commit, merge and rebase is signed with the key below. Signing runs your gpg or ssh \
                 program; a key with a passphrase needs an agent that can ask for it (pinentry-mac, ssh-agent).",
            ),
            Switch::new("gpg-sign")
                .checked(info.gpg_sign)
                .on_click({
                    let this = this.clone();
                    move |on, _, cx| {
                        let _ = this.update(cx, |this, cx| this.set_gpg_sign(*on, cx));
                    }
                })
                .into_any_element(),
        ),
        row(
            IconName::Signature,
            "Signature format",
            SharedString::from("gpg.format: a GPG key, or an SSH key as GitHub and GitLab also accept."),
            menu_button(
                "gpg-format",
                GPG_FORMAT_CHOICES
                    .iter()
                    .map(|(value, label)| (SharedString::from(*label), info.gpg_format.as_deref() == *value))
                    .collect(),
                {
                    let this = this.clone();
                    move |ix, _, cx| {
                        let _ = this.update(cx, |this, cx| this.set_gpg_format(GPG_FORMAT_CHOICES[ix].0, cx));
                    }
                },
            ),
        ),
    ]);
    if info.gpg_format.as_deref().is_none_or(|f| f == "openpgp") {
        items.push(gpg::gnupg_row(ui, info));
    }
    items.extend([row(
        IconName::KeyRound,
        "Signing key",
        SharedString::from(if info.gpg_format.as_deref() == Some("ssh") {
            "user.signingkey: the SSH public key file (~/.ssh/id_ed25519.pub) or the key itself."
        } else {
            "user.signingkey: the key's id or fingerprint (gpg --list-secret-keys). Empty: the key of your email."
        }),
        div().w(px(280.)).child(Input::new(&ui.signing_key)).into_any_element(),
    )]);
    if let Some(error) = &ui.git_error {
        items.push(row(IconName::TriangleAlert, "Not saved", error.clone(), div().into_any_element()));
    }
    let _ = cx;
    items
}

/// Settings › About › Updates: what the last check found, and the next step.
fn updates_row(p: Prefs) -> Item {
    use crate::updater::{self, State};
    let state = updater::state();
    let description = match &state {
        State::NotInstalled => "This copy was not installed by the release's installer (Setup.exe, or the app of the disk image on macOS): it does not update itself."
            .to_owned(),
        State::Idle => "Not looked for yet.".to_owned(),
        State::Checking => "Looking for a newer release…".to_owned(),
        State::UpToDate => "HimekoGit is up to date.".to_owned(),
        State::Available(v) => format!("Version {v} is available."),
        State::Downloading(v, percent) => format!("Downloading version {v}… {percent} %"),
        State::Ready(v) => {
            format!("Version {v} is downloaded: the Update button in the title bar restarts into it (or the next start does).")
        }
        State::Failed(e) => format!("The last check failed: {e}"),
    };
    let control = match &state {
        State::Ready(_) => div().into_any_element(),
        State::Available(_) => Button::new("update-download")
            .primary()
            .label("Download")
            .on_click(|_, _, cx| updater::run_in_background(cx, updater::download_available))
            .into_any_element(),
        _ => Button::new("update-check")
            .label(match state {
                State::Checking => "Checking…",
                State::Downloading(..) => "Downloading…",
                _ => "Check for updates",
            })
            .disabled(matches!(state, State::NotInstalled | State::Checking | State::Downloading(..)))
            .on_click(move |_, _, cx| {
                let download = p.auto_update;
                updater::run_in_background(cx, move || updater::check(download));
            })
            .into_any_element(),
    };
    row(IconName::RefreshCw, "Updates", SharedString::from(description), control)
}

/// A button showing the current choice, opening a menu of all of them; `pick` gets the index.
fn menu_button(
    id: &'static str,
    options: Vec<(SharedString, bool)>,
    pick: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let current = options.iter().find(|o| o.1).map(|o| o.0.clone()).unwrap_or_default();
    let pick = std::rc::Rc::new(pick);
    Button::new(id)
        .label(current)
        .dropdown_caret(true)
        .min_w(px(160.))
        .max_w(px(360.))
        .justify_between()
        .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
            for (ix, (label, selected)) in options.iter().enumerate() {
                let pick = pick.clone();
                menu = menu.item(
                    PopupMenuItem::new(label.clone())
                        .checked(*selected)
                        .on_click(move |_, window, cx| pick(ix, window, cx)),
                );
            }
            menu
        })
        .into_any_element()
}

/// A button showing the current choice, opening a menu of all of them.
fn dropdown(
    id: &'static str,
    options: impl IntoIterator<Item = (&'static str, bool)>,
    pick: impl Fn(usize, &mut Prefs) + Copy + 'static,
) -> AnyElement {
    let options: Vec<(&'static str, bool)> = options.into_iter().collect();
    let current = options.iter().find(|o| o.1).map(|o| o.0).unwrap_or_default();
    Button::new(id)
        .label(current)
        .dropdown_caret(true)
        .min_w(px(160.))
        .justify_between()
        .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
            for (ix, &(label, selected)) in options.iter().enumerate() {
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .checked(selected)
                        .on_click(move |_, _, cx| prefs::update(cx, |p| pick(ix, p))),
                );
            }
            menu
        })
        .into_any_element()
}

/// Round swatches side by side, the chosen one ringed; one without a colour is a text button.
/// The background picture: which one (or why it is not shown), Choose… and Remove.
fn picture_row(cx: &App) -> Item {
    let path = crate::backdrop::picture(cx);
    let description = match (&path, crate::backdrop::error(cx)) {
        (_, Some(error)) => error,
        (Some(path), None) => path.display().to_string(),
        (None, None) => {
            "A picture of yours behind the frame, shrunk to fit; the history and the diffs stay solid.".into()
        }
    };
    let choose = Button::new("picture-choose").small().label("Choose…").on_click(|_, window, cx| {
        let picked = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        window
            .spawn(cx, async move |cx| {
                if let Ok(Ok(Some(paths))) = picked.await
                    && let Some(path) = paths.into_iter().next()
                {
                    cx.update(|_, cx| crate::backdrop::set_picture(Some(path), cx)).ok();
                }
            })
            .detach();
    });
    let control = div()
        .flex()
        .gap_2()
        .child(choose)
        .when(path.is_some(), |el| {
            el.child(
                Button::new("picture-remove")
                    .small()
                    .label("Remove")
                    .on_click(|_, _, cx| crate::backdrop::set_picture(None, cx)),
            )
        })
        .into_any_element();
    row(IconName::Image, "Background picture", SharedString::from(description), control)
}

/// `color` as 0xRRGGBB (its alpha left out: the tint has its own).
fn rgb_of(color: gpui_kit::Hsla) -> u32 {
    let rgba = color.to_rgb();
    let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u32;
    (byte(rgba.r) << 16) | (byte(rgba.g) << 8) | byte(rgba.b)
}

fn swatches(
    id: &'static str,
    options: impl IntoIterator<Item = (&'static str, Option<gpui_kit::Hsla>, bool)>,
    pick: impl Fn(usize, &mut Prefs) + Copy + 'static,
    ring: gpui_kit::Hsla,
) -> AnyElement {
    div()
        .flex()
        .flex_wrap()
        .justify_end()
        .items_center()
        .gap_1p5()
        .children(options.into_iter().enumerate().map(|(ix, (label, color, selected))| {
            let on_click =
                move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| prefs::update(cx, |p| pick(ix, p));
            match color {
                Some(color) => div()
                    .id((id, ix))
                    .size(px(26.))
                    .p(px(2.))
                    .rounded_full()
                    .border_2()
                    .border_color(if selected { ring } else { gpui_kit::transparent_black() })
                    .cursor_pointer()
                    .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(label).build(window, cx))
                    .child(
                        div()
                            .size_full()
                            .rounded_full()
                            .bg(color)
                            .border_1()
                            .border_color(gpui_kit::white().opacity(0.18)),
                    )
                    .on_click(on_click)
                    .into_any_element(),
                None => Button::new((id, ix))
                    .small()
                    .label(label)
                    .outline()
                    .when(selected, |b| b.border_color(ring))
                    .on_click(on_click)
                    .into_any_element(),
            }
        }))
        .into_any_element()
}

/// "12 lanes", for the menu (which takes static labels).
fn lanes_label(n: u16) -> &'static str {
    match n {
        6 => "6 lanes",
        8 => "8 lanes",
        10 => "10 lanes",
        12 => "12 lanes",
        16 => "16 lanes",
        20 => "20 lanes",
        24 => "24 lanes",
        _ => "32 lanes",
    }
}

fn switch(id: &'static str, on: bool, set: impl Fn(bool, &mut Prefs) + Copy + 'static) -> AnyElement {
    Switch::new(id).checked(on).on_click(move |on, _, cx| prefs::update(cx, |p| set(*on, p))).into_any_element()
}

/// The open Settings window, so a second Cmd+, brings it forward.
struct Opened(AnyWindowHandle);

impl Global for Opened {}

/// Opens the Settings window, or brings it forward when it is open.
pub fn open(cx: &mut App) {
    if let Some(Opened(handle)) = cx.try_global::<Opened>()
        && handle.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        return;
    }
    let options = WindowOptions {
        titlebar: Some(TitlebarOptions { title: Some("Settings".into()), ..TitleBar::title_bar_options() }),
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(880.), px(620.)), cx))),
        window_min_size: Some(size(px(560.), px(360.))),
        window_background: crate::chrome::background(cx),
        app_id: Some(crate::chrome::APP_ID.into()),
        icon: crate::chrome::window_icon(),
        ..TitleBar::window_options()
    };
    let opened = gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| SettingsWindow::new(window, cx)));
    cx.spawn(async move |cx| {
        if let Ok((handle, _)) = opened.await {
            cx.update(|cx| cx.set_global(Opened(handle)));
        }
    })
    .detach();
}

struct SettingsWindow {
    page: Page,
    search: Entity<InputState>,
    wash: Entity<SliderState>,
    /// Settings › Appearance › Card cover.
    cover: Entity<SliderState>,
    /// Settings › Appearance › Background colour, a colour of one's own.
    tint: Entity<ColorPickerState>,
    /// The Git page's facts; `None` while they are read.
    git: Option<GitInfo>,
    /// The global user name and email, saved when the field is left or Enter pressed.
    user_name: Entity<InputState>,
    user_email: Entity<InputState>,
    /// user.signingkey, saved the same way.
    signing_key: Entity<InputState>,
    /// The last change to the global git configuration that failed.
    git_error: Option<SharedString>,
    /// Settings › About's card shows Himeko's portrait rather than the emblem.
    card_turned: bool,
    /// The pointer is over that card, which then leans a little.
    card_hovered: bool,
    this: WeakEntity<Self>,
    _subscriptions: [Subscription; 7],
}

impl SettingsWindow {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search settings").clean_on_escape());
        let search_changes = cx.observe(&search, |_, _, cx| cx.notify());
        // Typing at once searches.
        search.read(cx).focus_handle(cx).focus(window, cx);
        let start = prefs::get(cx).surface_wash as f32;
        let wash = cx.new(|_| SliderState::new().min(0.).max(100.).step(1.).default_value(start));
        let wash_changes = cx.subscribe(&wash, |_, _, event: &SliderEvent, cx| {
            let (SliderEvent::Change(value) | SliderEvent::Release(value)) = event;
            let wash = value.end().round().clamp(0., 100.) as u8;
            prefs::update(cx, |p| p.surface_wash = wash);
        });
        let (low, high) = (*crate::backdrop::CARD_COVER_RANGE.start(), *crate::backdrop::CARD_COVER_RANGE.end());
        let start = prefs::get(cx).card_cover as f32;
        let cover = cx.new(|_| SliderState::new().min(low as f32).max(high as f32).step(1.).default_value(start));
        let cover_changes = cx.subscribe(&cover, move |_, _, event: &SliderEvent, cx| {
            let (SliderEvent::Change(value) | SliderEvent::Release(value)) = event;
            let cover = value.end().round().clamp(low as f32, high as f32) as u8;
            prefs::update(cx, |p| p.card_cover = cover);
        });
        let tint = cx.new(|cx| {
            let state = ColorPickerState::new(window, cx);
            match prefs::get(cx).background_tint {
                Some(rgb) => state.default_value(gpui_kit::rgb(rgb)),
                None => state,
            }
        });
        let tint_changes = cx.subscribe(&tint, |_, _, event: &ColorPickerEvent, cx| {
            let ColorPickerEvent::Change(color) = event;
            let tint = color.map(rgb_of);
            prefs::update(cx, |p| p.background_tint = tint);
        });
        let user_name = cx.new(|cx| InputState::new(window, cx).placeholder("Your Name"));
        let user_email = cx.new(|cx| InputState::new(window, cx).placeholder("you@example.com"));
        let name_saves =
            cx.subscribe(&user_name, |this, _, event: &InputEvent, cx| this.save_user(event, USER_NAME, cx));
        let email_saves =
            cx.subscribe(&user_email, |this, _, event: &InputEvent, cx| this.save_user(event, USER_EMAIL, cx));
        let signing_key = cx.new(|cx| InputState::new(window, cx).placeholder("Key id, or ~/.ssh/id_ed25519.pub"));
        let key_saves =
            cx.subscribe(&signing_key, |this, _, event: &InputEvent, cx| this.save_user(event, SIGNING_KEY, cx));
        let mut this = Self {
            page: Page::General,
            search,
            wash,
            cover,
            tint,
            git: None,
            user_name,
            user_email,
            signing_key,
            git_error: None,
            card_turned: false,
            card_hovered: false,
            this: cx.entity().downgrade(),
            _subscriptions: [
                search_changes,
                wash_changes,
                cover_changes,
                tint_changes,
                name_saves,
                email_saves,
                key_saves,
            ],
        };
        this.load_git(window, cx);
        this
    }

    /// Reads what the Git page shows. Finding the gits and gpg and reading the configuration runs
    /// them several times: off this thread.
    fn load_git(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let info = cx.background_executor().spawn(async { GitInfo::load() }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.user_name.update(cx, |s, cx| s.set_value(info.user_name.clone(), window, cx));
                this.user_email.update(cx, |s, cx| s.set_value(info.user_email.clone(), window, cx));
                this.signing_key.update(cx, |s, cx| s.set_value(info.signing_key.clone(), window, cx));
                this.git = Some(info);
                cx.notify();
            });
        })
        .detach();
    }

    /// Writes the name, email or signing key to the global configuration when its field is left or Enter
    /// pressed, if it changed.
    fn save_user(&mut self, event: &InputEvent, key: &'static str, cx: &mut Context<Self>) {
        if !matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
            return;
        }
        let Some(info) = self.git.as_mut() else { return };
        let (input, saved) = match key {
            USER_NAME => (&self.user_name, &mut info.user_name),
            USER_EMAIL => (&self.user_email, &mut info.user_email),
            _ => (&self.signing_key, &mut info.signing_key),
        };
        let value = input.read(cx).value().trim().to_owned();
        if value == *saved {
            return;
        }
        match himeko_core::git::set_global_config(key, Some(&value)) {
            Ok(()) => {
                *saved = value;
                self.git_error = None;
            }
            Err(e) => self.git_error = Some(format!("Cannot set {key}: {e:#}").into()),
        }
        cx.notify();
    }

    fn set_gpg_sign(&mut self, on: bool, cx: &mut Context<Self>) {
        // Off removes it: git's default is not to sign.
        match himeko_core::git::set_global_config(GPG_SIGN, on.then_some("true")) {
            Ok(()) => {
                if let Some(info) = self.git.as_mut() {
                    info.gpg_sign = on;
                }
                self.git_error = None;
            }
            Err(e) => self.git_error = Some(format!("Cannot set {GPG_SIGN}: {e:#}").into()),
        }
        cx.notify();
    }

    fn set_gpg_format(&mut self, value: Option<&str>, cx: &mut Context<Self>) {
        match himeko_core::git::set_global_config(GPG_FORMAT, value) {
            Ok(()) => {
                if let Some(info) = self.git.as_mut() {
                    info.gpg_format = value.map(str::to_owned);
                }
                self.git_error = None;
            }
            Err(e) => self.git_error = Some(format!("Cannot set {GPG_FORMAT}: {e:#}").into()),
        }
        cx.notify();
    }

    fn set_autocrlf(&mut self, value: Option<&str>, cx: &mut Context<Self>) {
        match himeko_core::git::set_global_config(AUTOCRLF, value) {
            Ok(()) => {
                if let Some(info) = self.git.as_mut() {
                    info.autocrlf = value.map(str::to_owned);
                }
                self.git_error = None;
            }
            Err(e) => self.git_error = Some(format!("Cannot set {AUTOCRLF}: {e:#}").into()),
        }
        cx.notify();
    }

    fn nav(&self, query_empty: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .id("settings-nav")
            .w(px(220.))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .px_3()
            .pb_3()
            .flex()
            .flex_col()
            .gap_0p5()
            .child(div().px_2().pb_3().text_xl().font_weight(FontWeight::SEMIBOLD).child("Settings"))
            .child(
                div()
                    .pb_2()
                    .child(Input::new(&self.search).prefix(Icon::new(IconName::Search).small()).cleanable(true)),
            )
            .children(PAGES.iter().enumerate().map(|(ix, &(page, icon, name))| {
                let on = query_empty && page == self.page;
                div()
                    .id(("settings-page", ix))
                    .h(px(34.))
                    .px_3()
                    .flex()
                    .items_center()
                    .gap_3()
                    .rounded(theme.radius)
                    .text_sm()
                    .cursor_pointer()
                    .when(on, |d| d.bg(theme.accent).font_weight(FontWeight::MEDIUM))
                    .when(!on, |d| d.hover(|s| s.bg(theme.accent.opacity(0.5))))
                    .child(Icon::new(icon).small().text_color(if on { theme.primary } else { theme.muted_foreground }))
                    .child(name)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.page = page;
                        // Picking a page ends a search.
                        this.search.update(cx, |s, cx| s.set_value("", window, cx));
                        cx.notify();
                    }))
            }))
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = prefs::get(cx);
        // A swatch or Default chosen: the colour picker follows (not while it is open, being used).
        let tint = p.background_tint.map(|c| gpui_kit::Hsla::from(gpui_kit::rgb(c)));
        let picker = self.tint.read(cx);
        if !picker.is_open() && picker.value().map(rgb_of) != p.background_tint {
            self.tint.update(cx, |state, cx| match tint {
                Some(color) => state.set_value(color, window, cx),
                None => state.clear_value(window, cx),
            });
        }
        let query = self.search.read(cx).value().trim().to_lowercase();
        let (title, body): (SharedString, Vec<AnyElement>) = if query.is_empty() {
            (
                page_name(self.page).into(),
                items(self.page, p, self, cx)
                    .into_iter()
                    // The About page's head shows the name and version: their row is for a search.
                    .filter(|i| !matches!(i, Item::Row(r) if self.page == Page::About && r.title == "HimekoGit"))
                    .map(|i| item(i, None, cx))
                    .collect(),
            )
        } else {
            // Every setting whose title or explanation has all the words typed, from every page.
            let words: Vec<&str> = query.split_whitespace().collect();
            let found: Vec<AnyElement> = PAGES
                .iter()
                .flat_map(|&(page, _, _)| items(page, p, self, cx).into_iter().map(move |i| (page, i)))
                .filter_map(|(page, i)| match i {
                    Item::Row(r) => {
                        let text =
                            format!("{} {}", r.title, r.description.as_deref().unwrap_or_default()).to_lowercase();
                        words.iter().all(|w| text.contains(w)).then_some((page, r))
                    }
                    Item::Section(_) | Item::Warning(_) => None,
                })
                .map(|(page, r)| item(Item::Row(r), Some(page_name(page)), cx))
                .collect();
            let body = if found.is_empty() {
                vec![
                    div()
                        .py_4()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child("No matching settings")
                        .into_any_element(),
                ]
            } else {
                found
            };
            ("Search results".into(), body)
        };
        let head = (query.is_empty() && self.page == Page::About).then(|| about_card::header(self, cx));
        let theme = cx.theme();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(if crate::chrome::see_through(cx) {
                theme.background.opacity(crate::chrome::wash(cx))
            } else {
                theme.background
            })
            .text_color(theme.foreground)
            .child(TitleBar::new().bg(gpui_kit::transparent_black()).border_color(gpui_kit::transparent_black()))
            .child(
                div().flex_1().min_h_0().flex().child(self.nav(query.is_empty(), cx)).child(
                    div().id("settings-body").flex_1().min_w_0().h_full().overflow_y_scroll().child(
                        div()
                            .w_full()
                            .max_w(px(760.))
                            .px_6()
                            .pb_8()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(div().pb_2().text_xl().font_weight(FontWeight::SEMIBOLD).child(title))
                            .children(head)
                            .children(body),
                    ),
                ),
            )
    }
}

/// An item as drawn; `page` names the page a search result comes from.
fn item(item: Item, page: Option<&'static str>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    match item {
        Item::Warning(text) => {
            let danger = theme.danger;
            div()
                .px_4()
                .py_3()
                .flex()
                .items_start()
                .gap_3()
                .rounded(theme.radius_lg)
                .bg(danger.opacity(0.12))
                .border_1()
                .border_color(danger.opacity(0.5))
                .child(Icon::new(IconName::TriangleAlert).size(px(18.)).flex_none().text_color(danger))
                .child(div().flex_1().min_w_0().text_sm().child(text))
                .into_any_element()
        }
        Item::Section(title) => {
            div().pt_4().pb_1().text_sm().font_weight(FontWeight::SEMIBOLD).child(title).into_any_element()
        }
        Item::Row(r) => div()
            .min_h(px(64.))
            .px_4()
            .py_3()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_4()
            .gap_y_2()
            .rounded(theme.radius_lg)
            // Over the material, cards stay readable at any wash.
            .bg(if crate::chrome::see_through(cx) {
                theme.secondary.opacity(0.55 + 0.45 * crate::chrome::wash(cx))
            } else {
                theme.secondary.opacity(0.6)
            })
            .border_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex_1()
                    .min_w(px(200.))
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(Icon::new(r.icon).size(px(18.)).flex_none().text_color(theme.foreground))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(div().text_sm().child(r.title))
                            .children(
                                r.description.map(|d| div().text_xs().text_color(theme.muted_foreground).child(d)),
                            ),
                    ),
            )
            .children(page.map(|name| div().flex_none().text_xs().text_color(theme.muted_foreground).child(name)))
            .child(div().flex_none().ml_auto().child(r.control))
            .into_any_element(),
    }
}

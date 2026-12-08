//! Finding commits from the bar above the history (message, author or id; Enter goes to the next
//! match), and a file's history in a dialog.

use std::rc::Rc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, Context, Focusable as _, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use himeko_core::repo::Repository;
use himeko_core::search::{self, FileCommit};

use super::Workspace;

/// Matches looked at, at most.
const MAX_MATCHES: usize = 1000;
/// Typing pauses this long before the search runs.
const TYPING_PAUSE: Duration = Duration::from_millis(250);

/// The search of the history: what was typed, and the matching commits found for it.
#[derive(Default)]
pub(super) struct Search {
    pub query: String,
    pub results: Rc<Vec<String>>,
    /// The match shown (index into `results`).
    pub pos: usize,
    pub running: bool,
}

impl Workspace {
    /// The query changed: search again after a pause in typing, then show the first match.
    pub(super) fn search_changed(&mut self, query: String, cx: &mut Context<Self>) {
        self.search = Search { query: query.clone(), ..Search::default() };
        let Some(path) = self.current_path().map(|p| p.to_path_buf()) else { return };
        if query.trim().is_empty() {
            self._search = None;
            cx.notify();
            return;
        }
        self.search.running = true;
        cx.notify();
        self._search = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TYPING_PAUSE).await;
            let q = query.clone();
            let found = cx
                .background_executor()
                .spawn(async move { search::commits(&Repository::open(&path)?, &q, MAX_MATCHES) })
                .await;
            this.update(cx, |this, cx| {
                if this.search.query != query {
                    return;
                }
                this.search.running = false;
                this.search.results = Rc::new(found.unwrap_or_default());
                if let Some(id) = this.search.results.first().cloned() {
                    this.jump_to_commit(&id, cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Shows the next match (`delta` 1) or the previous one (-1), wrapping around.
    pub(super) fn search_step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let n = self.search.results.len();
        if n == 0 {
            return;
        }
        self.search.pos = (self.search.pos as isize + delta).rem_euclid(n as isize) as usize;
        let id = self.search.results[self.search.pos].clone();
        self.jump_to_commit(&id, cx);
        cx.notify();
    }

    pub(super) fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_input.focus_handle(cx).focus(window, cx);
    }

    /// Above the history: the search box, and where in the matches the shown one is.
    pub(super) fn search_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let n = self.search.results.len();
        let status: Option<SharedString> = if self.search.query.trim().is_empty() {
            None
        } else if self.search.running {
            Some("Searching…".into())
        } else if n == 0 {
            Some("No matches".into())
        } else {
            Some(format!("{} of {}{}", self.search.pos + 1, n, if n >= MAX_MATCHES { "+" } else { "" }).into())
        };
        let has_matches = n > 0;
        div()
            .flex_none()
            .h(px(36.))
            .px_2()
            .flex()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(border)
            .child(
                div().w(px(320.)).child(
                    Input::new(&self.search_input)
                        .small()
                        .prefix(Icon::new(IconName::Search).size(px(14.)).text_color(muted))
                        .cleanable(true),
                ),
            )
            .children(status.map(|s| div().text_xs().text_color(muted).child(s)))
            .when(has_matches, |d| {
                d.child(
                    Button::new("search-prev")
                        .ghost()
                        .xsmall()
                        .icon(IconName::ChevronUp)
                        .tooltip("Previous match (Shift+Enter)")
                        .on_click(cx.listener(|this, _, _, cx| this.search_step(-1, cx))),
                )
                .child(
                    Button::new("search-next")
                        .ghost()
                        .xsmall()
                        .icon(IconName::ChevronDown)
                        .tooltip("Next match (Enter)")
                        .on_click(cx.listener(|this, _, _, cx| this.search_step(1, cx))),
                )
            })
            .into_any_element()
    }

    /// Reads the commits that changed `path` (following renames), then lists them in a dialog;
    /// clicking one shows it in the history with that file selected.
    pub(crate) fn show_file_history(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(history) = self.history() else { return };
        let repo = history.repo.clone();
        let p = path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result =
                cx.background_executor().spawn(async move { search::file_history(&repo, &p, MAX_MATCHES) }).await;
            this.update_in(cx, |this, window, cx| match result {
                Ok(commits) => this.file_history_dialog(path, Rc::new(commits), window, cx),
                Err(e) => window.push_notification(
                    Notification::error(format!("Cannot read the history of {path}: {e:#}"))
                        .placement(Anchor::BottomRight),
                    cx,
                ),
            })
            .ok();
        })
        .detach();
    }

    fn file_history_dialog(
        &mut self,
        path: String,
        commits: Rc<Vec<FileCommit>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let workspace = cx.entity().downgrade();
        let title: SharedString = format!("History of {path}").into();
        window.open_dialog(cx, move |dialog, _, cx| {
            let theme = cx.theme();
            let (muted, hover) = (theme.muted_foreground, theme.list_hover);
            let rows = commits.iter().enumerate().map(|(ix, c)| {
                let (workspace, id, file) = (workspace.clone(), c.id.clone(), c.path.clone());
                let renamed = (c.path != path).then(|| format!("as {}", c.path));
                div()
                    .id(("file-commit", ix))
                    .px_2()
                    .py_1()
                    .rounded(px(crate::style::ROW_RADIUS))
                    .flex()
                    .flex_col()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(c.subject.clone()),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .font_family(crate::style::MONO)
                                    .text_xs()
                                    .text_color(muted)
                                    .child(c.id[..8.min(c.id.len())].to_owned()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .text_xs()
                            .text_color(muted)
                            .child(c.author.clone())
                            .child(crate::style::format_list_time(c.time))
                            .children(renamed),
                    )
                    .on_click(move |_, window, cx| {
                        let (id, file) = (id.clone(), file.clone());
                        workspace.update(cx, |this, cx| this.show_commit_file(&id, file, cx)).ok();
                        window.close_dialog(cx);
                    })
            });
            let count = commits.len();
            dialog.title(title.clone()).w(px(620.)).child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().text_sm().text_color(muted).child(match count {
                        0 => "No commit of the current branch changed this file.".to_owned(),
                        1 => "1 commit of the current branch changed it.".to_owned(),
                        n => format!("{n} commits of the current branch changed it, newest first."),
                    }))
                    .child(
                        div().id("file-history").max_h(px(460.)).overflow_y_scroll().flex().flex_col().children(rows),
                    ),
            )
        });
    }

    /// Selects commit `id` in the history with `file` chosen in its changes.
    fn show_commit_file(&mut self, id: &str, file: String, cx: &mut Context<Self>) {
        self.set_view(super::View::History, cx);
        self.detail_tab = super::DetailTab::Changes;
        self.pending_file = Some(file);
        self.jump_to_commit(id, cx);
    }
}

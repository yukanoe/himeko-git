//! Above a diff: the file's path, finding text in the diff (Cmd/Ctrl+Alt+F), and, for a
//! commit's diff, showing it without whitespace changes.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, IntoElement as _, ParentElement as _, ScrollStrategy, Styled as _,
    Subscription, Window, div, px,
};
use himeko_core::diff::{DiffLine, FileDiff};

use super::{Pending, View, Workspace};
use crate::diff_view::{ShownDiff, shown_text};

/// Where a diff's text was found: per match, its line and the byte range in the line as shown.
pub(crate) type Hits = Rc<Vec<(usize, Range<usize>)>>;

/// The find box above the diffs, and where in its matches the shown one is.
pub(crate) struct DiffFind {
    pub(crate) input: Entity<InputState>,
    pub(crate) _events: Subscription,
    pub(crate) open: bool,
    pub(crate) pos: usize,
    /// The matches of the last query in the last diff searched (by its address), kept so a
    /// redraw does not search again.
    cache: RefCell<Option<(String, usize, Hits)>>,
}

impl DiffFind {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find in diff"));
        let events = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| match event {
            InputEvent::Change => {
                this.diff_find.pos = 0;
                this.reveal_found(cx);
            }
            InputEvent::PressEnter { shift, .. } => this.diff_find_step(if *shift { -1 } else { 1 }, cx),
            _ => {}
        });
        DiffFind { input, _events: events, open: false, pos: 0, cache: RefCell::new(None) }
    }
}

/// Every place `query` is in the text of `diff`'s lines (not the hunk headers), ignoring ASCII
/// case, in order. Ranges are in the text as shown (tabs as spaces), so they line up with its
/// colors.
pub(crate) fn find_hits(diff: &ShownDiff, query: &str) -> Vec<(usize, Range<usize>)> {
    let FileDiff::Text(lines) = &diff.diff else { return Vec::new() };
    let query = query.to_ascii_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    for (ix, line) in lines.iter().enumerate() {
        let (DiffLine::Context { text, .. } | DiffLine::Added { text, .. } | DiffLine::Removed { text, .. }) = line
        else {
            continue;
        };
        let text = shown_text(text).to_ascii_lowercase();
        let mut from = 0;
        while let Some(at) = text[from..].find(&query) {
            let start = from + at;
            hits.push((ix, start..start + query.len()));
            from = start + query.len();
        }
    }
    hits
}

impl Workspace {
    /// The diff on screen, and its scroll handle.
    fn diff_on_screen(&self) -> Option<(Rc<ShownDiff>, &gpui_kit::UniformListScrollHandle)> {
        let (diff, scroll) = match self.view {
            View::Changes => (&self.change_diff, &self.change_diff_scroll),
            View::History => (&self.diff, &self.diff_scroll),
        };
        match diff {
            Pending::Loaded(d) => Some((d.clone(), scroll)),
            _ => None,
        }
    }

    /// The matches of the find box in `diff`, while it is open.
    pub(crate) fn found_in(&self, diff: &Rc<ShownDiff>, cx: &gpui_kit::App) -> Option<Hits> {
        if !self.diff_find.open {
            return None;
        }
        let query = self.diff_find.input.read(cx).value().to_string();
        let key = Rc::as_ptr(diff) as usize;
        let mut cache = self.diff_find.cache.borrow_mut();
        if let Some((q, k, hits)) = cache.as_ref()
            && *q == query
            && *k == key
        {
            return Some(hits.clone());
        }
        let hits: Hits = Rc::new(find_hits(diff, &query));
        *cache = Some((query, key, hits.clone()));
        Some(hits)
    }

    /// The match shown now, among `hits`.
    pub(crate) fn current_hit(&self, hits: &Hits) -> Option<usize> {
        (!hits.is_empty()).then(|| self.diff_find.pos.min(hits.len() - 1))
    }

    /// Opens the find box (or puts the cursor back in it), its text selected.
    pub(crate) fn open_diff_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.diff_find.open = true;
        let input = self.diff_find.input.clone();
        input.update(cx, |state, cx| {
            state.focus(window, cx);
            state.select_all(window, cx);
        });
        self.reveal_found(cx);
        cx.notify();
    }

    /// Closes the find box; `false` when it was not open.
    pub(crate) fn close_diff_find(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !std::mem::take(&mut self.diff_find.open) {
            return false;
        }
        self.focus.focus(window, cx);
        cx.notify();
        true
    }

    /// Shows the next (`delta` 1) or previous (-1) match, round past the ends.
    pub(crate) fn diff_find_step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some((diff, _)) = self.diff_on_screen() else { return };
        let Some(hits) = self.found_in(&diff, cx) else { return };
        if hits.is_empty() {
            return;
        }
        let n = hits.len() as isize;
        let pos = self.current_hit(&hits).unwrap_or(0) as isize;
        self.diff_find.pos = (pos + delta).rem_euclid(n) as usize;
        self.reveal_found(cx);
    }

    /// Scrolls the diff to the match shown now.
    pub(crate) fn reveal_found(&mut self, cx: &mut Context<Self>) {
        if let Some((diff, scroll)) = self.diff_on_screen()
            && let Some(hits) = self.found_in(&diff, cx)
            && let Some(pos) = self.current_hit(&hits)
        {
            scroll.scroll_to_item(hits[pos].0, ScrollStrategy::Center);
        }
        cx.notify();
    }

    /// How a commit's (or two branches') diffs are read: the whole file is chosen apart for each.
    pub(crate) fn diff_options(&self) -> himeko_core::diff::Options {
        let whole_file = if self.compare.is_some() { self.whole_file_compare } else { self.whole_file_commits };
        himeko_core::diff::Options { ignore_whitespace: self.ignore_whitespace, whole_file }
    }

    /// Shows a commit's (or two branches') diffs as the whole file or only around the changes,
    /// and reads the shown one again.
    pub(crate) fn toggle_whole_file(&mut self, cx: &mut Context<Self>) {
        let whole_file =
            if self.compare.is_some() { &mut self.whole_file_compare } else { &mut self.whole_file_commits };
        *whole_file = !*whole_file;
        if let Some(ix) = self.selected_file {
            self.select_file(ix, cx);
        }
        cx.notify();
    }

    /// Shows a commit's diffs with or without the changes that are whitespace only, and reads the
    /// shown one again.
    pub(crate) fn toggle_ignore_whitespace(&mut self, cx: &mut Context<Self>) {
        self.ignore_whitespace = !self.ignore_whitespace;
        if let Some(ix) = self.selected_file {
            self.select_file(ix, cx);
        }
        cx.notify();
    }

    /// Above a diff: the path of `diff`, the find box when open, and its buttons. `whitespace`
    /// adds the button that hides whitespace changes (a commit's diff: not local changes, whose
    /// hunks are staged as git shows them).
    pub(crate) fn diff_bar(&self, diff: &Rc<ShownDiff>, whitespace: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let find_shortcut = if cfg!(target_os = "macos") { "Cmd+Option+F" } else { "Ctrl+Alt+F" };
        let find = self.diff_find.open.then(|| {
            let hits = self.found_in(diff, cx).unwrap_or_default();
            let query_empty = self.diff_find.input.read(cx).value().is_empty();
            let status = match self.current_hit(&hits) {
                _ if query_empty => None,
                None => Some("No matches".to_owned()),
                Some(pos) => Some(format!("{} of {}", pos + 1, hits.len())),
            };
            let has_hits = !hits.is_empty();
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap_1()
                .child(
                    div().w(px(220.)).child(
                        Input::new(&self.diff_find.input)
                            .xsmall()
                            .prefix(gpui_kit::component::Icon::new(IconName::Search).size(px(12.)).text_color(muted)),
                    ),
                )
                .children(status.map(|s| div().flex_none().text_xs().text_color(muted).child(s)))
                .when(has_hits, |d| {
                    d.child(
                        Button::new("diff-find-prev")
                            .ghost()
                            .xsmall()
                            .icon(IconName::ChevronUp)
                            .tooltip("Previous match (Shift+Enter)")
                            .on_click(cx.listener(|this, _, _, cx| this.diff_find_step(-1, cx))),
                    )
                    .child(
                        Button::new("diff-find-next")
                            .ghost()
                            .xsmall()
                            .icon(IconName::ChevronDown)
                            .tooltip("Next match (Enter)")
                            .on_click(cx.listener(|this, _, _, cx| this.diff_find_step(1, cx))),
                    )
                })
                .child(
                    Button::new("diff-find-close")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Close)
                        .tooltip("Close (Esc)")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close_diff_find(window, cx);
                        })),
                )
        });
        div()
            .flex_none()
            .h(px(30.))
            .pl_3()
            .pr_1()
            .flex()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(border)
            .text_xs()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(crate::style::MONO)
                    .text_color(muted)
                    .child(diff.path.clone()),
            )
            .children(find)
            .when(!self.diff_find.open, |d| {
                d.child(
                    Button::new("diff-find")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Search)
                        .tooltip(format!("Find in this diff ({find_shortcut})"))
                        .on_click(cx.listener(|this, _, window, cx| this.open_diff_find(window, cx))),
                )
            })
            .when(whitespace, |d| {
                let whole_file = self.diff_options().whole_file;
                d.child(
                    Button::new("diff-whole-file")
                        .ghost()
                        .xsmall()
                        .icon(IconName::UnfoldVertical)
                        .selected(whole_file)
                        .tooltip(if whole_file {
                            "Whole file: on (click to show only the lines around each change)"
                        } else {
                            "Whole file (show every line of the file, not only around the changes)"
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_whole_file(cx))),
                )
                .child(
                    Button::new("diff-whitespace")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Pilcrow)
                        .selected(self.ignore_whitespace)
                        .tooltip(if self.ignore_whitespace {
                            "Ignore whitespace: on (click to show whitespace changes again)"
                        } else {
                            "Ignore whitespace (hide changes that are only indentation or trailing spaces)"
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_ignore_whitespace(cx))),
                )
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(lines: Vec<DiffLine>) -> ShownDiff {
        crate::diff_view::decorate("a.txt", FileDiff::Text(lines), true)
    }

    #[test]
    fn finds_every_match_ignoring_case_in_shown_text() {
        let diff = shown(vec![
            DiffLine::Hunk("@@ -1,2 +1,2 @@ Foo".into()),
            DiffLine::Context { old: 1, new: 1, text: "foo FOO".into() },
            DiffLine::Removed { old: 2, text: "\tbar".into() },
            DiffLine::Added { new: 2, text: "\tfoo".into() },
        ]);
        // The hunk header is not searched; a tab counts as the four spaces drawn.
        assert_eq!(find_hits(&diff, "Foo"), [(1, 0..3), (1, 4..7), (3, 4..7)]);
        assert!(find_hits(&diff, "").is_empty());
        assert!(find_hits(&diff, "baz").is_empty());
    }
}

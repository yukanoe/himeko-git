//! Below the commit list: the selected commit's message and files (left), the selected file's
//! diff (right). Rendering only; the workspace owns the state and the loading.

use gpui_kit::assets::IconName;
use gpui_kit::base::SelectableText;
use gpui_kit::component::ActiveTheme as _;
use std::ops::Range;

use gpui_kit::{
    AnyElement, App, Div, ElementId, FontWeight, HighlightStyle, Hsla, InteractiveElement as _, IntoElement,
    MouseButton, ObjectFit, ParentElement as _, SharedString, Styled as _, StyledImage as _, Window, div, img,
    prelude::FluentBuilder as _, px,
};
use himeko_core::details::{ChangeKind, CommitDetails, FileChange};
use himeko_core::diff::DiffLine;
use himeko_core::log::Commit;

use crate::diff_view::{BinaryLook, LineLook, SideLook, format_size, shown_text};
use crate::style::{self, MONO};

pub const FILE_ROW_HEIGHT: f32 = 24.;
pub const DIFF_ROW_HEIGHT: f32 = 20.;

/// One line above the selected commit's files and diff: author, id, date and subject. Taken
/// from the history, so it shows at once and stays put while the details load; with no commit
/// selected the line is still there, empty, so the panes below do not move.
/// `on_github`: the repository has a remote on GitHub (for the author's picture).
pub fn summary_line(commit: Option<&Commit>, on_github: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let line = div()
        .flex_none()
        .h(px(30.))
        .px_3()
        .flex()
        .items_center()
        .gap_2()
        .border_b_1()
        .border_color(theme.border)
        .text_sm();
    let Some(commit) = commit else { return line };
    // Each part can be selected with the mouse (a double click takes a word) and copied as shown:
    // a subject cut short copies with its "…". The ids carry the commit's, so a selection does
    // not outlive the commit it was made in.
    let text = |part: &str, value: String| {
        crate::visible_text::VisibleText::new(SharedString::from(format!("summary-{part}-{}", commit.id)), value)
    };
    line.child(style::author_avatar(&commit.author, &commit.author_email, on_github, 18., cx))
        .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(text("author", commit.author.clone())))
        .child(
            div()
                .flex_none()
                .font_family(MONO)
                .text_color(theme.muted_foreground)
                .child(text("id", commit.short_id().to_owned())),
        )
        .child(
            div().flex_none().text_color(theme.muted_foreground).child(text("date", style::format_time(commit.time))),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(text("subject", commit.subject.clone())),
        )
}

/// The line above the file tree ("3 files changed"); the same height while loading, when it
/// is empty.
pub fn files_label(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .flex_none()
        .h(px(24.))
        .px_3()
        .flex()
        .items_center()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// The selected commit's full message and metadata (the Commit tab). The message and each value
/// can be selected with the mouse and copied; the labels cannot.
pub fn header(details: &CommitDetails, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let (subject, body) = details.message.split_once('\n').unwrap_or((&details.message, ""));
    // The labels in a column wide enough for the longest ("Committer") on one line; only a value
    // that is an id is in the monospaced font, so the labels all keep the same width.
    let meta = |label: &'static str, value: String, mono: bool| {
        div()
            .flex()
            .gap_2()
            .child(div().w(px(76.)).flex_none().whitespace_nowrap().text_color(theme.muted_foreground).child(label))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when(mono, |d| d.font_family(MONO))
                    .child(SelectableText::new(SharedString::from(format!("commit-{label}")), value)),
            )
    };
    let parents = details.parents.iter().map(|p| &p[..p.len().min(8)]).collect::<Vec<_>>().join(", ");
    let committed_by = (details.committer != details.author).then(|| {
        meta("Committer", format!("{} · {}", details.committer, style::format_time(details.commit_time)), false)
    });

    div()
        .flex_none()
        .p_3()
        .flex()
        .flex_col()
        .gap_2()
        .border_b_1()
        .border_color(theme.border)
        .child(div().font_weight(FontWeight::SEMIBOLD).child(SelectableText::new("commit-subject", subject.to_owned())))
        .children((!body.trim().is_empty()).then(|| {
            div()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(SelectableText::new("commit-body", body.trim().to_owned()))
        }))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_0p5()
                .text_sm()
                .child(meta("Author", format!("{} <{}>", details.author, details.author_email), false))
                .child(meta("Date", style::format_time(details.author_time), false))
                .children(committed_by)
                .child(meta("Commit", details.id.clone(), true))
                .children((!parents.is_empty()).then(|| meta("Parents", parents, true))),
        )
}

/// A list row inset from the pane's edges, its highlight rounded.
fn inset(inner: Div) -> Div {
    div().w_full().h(px(style::row_h(FILE_ROW_HEIGHT))).px_1().child(inner.size_full().rounded(px(style::ROW_RADIUS)))
}

/// Every other row lightly shaded, when the user wants that.
pub fn striped(row: Div, ix: usize, cx: &App) -> Div {
    let on = ix % 2 == 1 && crate::prefs::get(cx).striped_rows;
    row.when(on, |d| d.bg(cx.theme().list_even))
}

/// Indent per folder level of the file tree.
const TREE_INDENT: f32 = 16.;

/// A folder of the file tree, with its fold chevron.
pub fn folder_row(name: &str, depth: usize, folded: bool, cx: &App) -> Div {
    let theme = cx.theme();
    inset(
        div()
            .pl(px(4. + depth as f32 * TREE_INDENT))
            .pr_3()
            .flex()
            .items_center()
            .gap_1()
            .text_sm()
            .hover(|s| s.bg(theme.list_hover))
            .child(div().w(px(12.)).flex_none().text_color(theme.muted_foreground).child(if folded {
                "▸"
            } else {
                "▾"
            }))
            .child(div().flex_none().text_color(style::folder_fg(cx)).child(IconName::Folder))
            .child(div().ml_1().flex_1().min_w_0().truncate().child(name.to_owned())),
    )
}

/// A file of the file tree: change letter and name; a rename shows where it came from.
pub fn file_row(file: &FileChange, name: &str, depth: usize, selected: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let (letter, color) = change_letter(file.kind, cx);
    inset(
        div()
            // Lined up with folder names: past the chevron's width.
            .pl(px(4. + depth as f32 * TREE_INDENT + 16.))
            .pr_3()
            .flex()
            .items_center()
            .gap_2()
            .text_sm()
            .when_selected(selected, theme.list_active)
            .when(!selected, |d| d.hover(|s| s.bg(theme.list_hover)))
            .child(div().w(px(14.)).flex_none().font_weight(FontWeight::BOLD).text_color(color).child(letter))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .overflow_hidden()
                    .child(div().flex_none().child(name.to_owned()))
                    .children(file.old_path.as_ref().map(|old| {
                        div().ml_2().truncate().text_color(theme.muted_foreground).child(format!("← {old}"))
                    })),
            ),
    )
}

/// The letter and color that mark a kind of change.
fn change_letter(kind: ChangeKind, cx: &App) -> (&'static str, Hsla) {
    let theme = cx.theme();
    match kind {
        ChangeKind::Added => ("A", style::added_fg(cx)),
        ChangeKind::Deleted => ("D", style::removed_fg(cx)),
        ChangeKind::Renamed => ("R", theme.primary),
        ChangeKind::Copied => ("C", theme.primary),
        ChangeKind::TypeChanged => ("T", theme.muted_foreground),
        ChangeKind::Modified => ("M", style::modified_fg(cx)),
        ChangeKind::Untracked => ("?", style::added_fg(cx)),
        ChangeKind::Conflicted => ("!", style::removed_fg(cx)),
    }
}

/// A file of the Local Changes lists: change letter, name, then its folder.
pub fn change_row(file: &FileChange, selected: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let (letter, color) = change_letter(file.kind, cx);
    let (dir, name) = match file.path.rsplit_once('/') {
        Some((dir, name)) => (dir.to_owned(), name.to_owned()),
        None => (String::new(), file.path.clone()),
    };
    inset(
        div()
            .px_2()
            .flex()
            .items_center()
            .gap_2()
            .text_sm()
            .when_selected(selected, theme.list_active)
            .when(!selected, |d| d.hover(|s| s.bg(theme.list_hover)))
            .child(div().w(px(14.)).flex_none().font_weight(FontWeight::BOLD).text_color(color).child(letter))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .overflow_hidden()
                    .child(div().flex_none().child(name))
                    .child(div().ml_2().truncate().text_color(theme.muted_foreground).child(dir)),
            ),
    )
}

/// One row of the diff: old and new line numbers, then the text on a colored background.
/// One row of the diff: line numbers (old, new; a side the diff does not have is left out), then
/// the text on a colored background, in syntax colors with the changed part of a paired line
/// marked, and `found` (matches of the find box, each with its background) over that. The text
/// can be selected and copied (Cmd/Ctrl+C), across rows, without the numbers
/// and the +/- signs; `id` and `ix` tell the rows apart. A click on a line number calls
/// `on_number`.
pub fn diff_row(
    line: &DiffLine,
    look: Option<&LineLook>,
    found: &[(Range<usize>, Hsla)],
    (old_side, new_side): (bool, bool),
    (id, ix): (&'static str, usize),
    on_number: &LineNumberClick,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let number = |n: Option<u32>, side: LineSide| {
        let cell = div()
            .w(px(NUMBER_WIDTH))
            .flex_none()
            .pr_2()
            .flex()
            .justify_end()
            .text_color(theme.muted_foreground)
            .child(n.map(|n| n.to_string()).unwrap_or_default());
        let Some(n) = n else { return cell };
        let on_number = on_number.clone();
        cell.cursor_pointer().hover(|d| d.text_color(theme.foreground)).on_mouse_down(
            MouseButton::Left,
            move |event, window, cx| {
                cx.stop_propagation();
                on_number(side, n, event.modifiers.shift, window, cx);
            },
        )
    };
    let numbers = |old: Option<u32>, new: Option<u32>| {
        div()
            .flex_none()
            .flex()
            .when(old_side, |d| d.child(number(old, LineSide::Old)))
            .when(new_side, |d| d.child(number(new, LineSide::New)))
    };
    let columns = usize::from(old_side) + usize::from(new_side);
    let row = div()
        .h(px(style::row_h(DIFF_ROW_HEIGHT)))
        .w_full()
        .relative()
        .flex()
        .items_center()
        .font_family(MONO)
        .text_sm();
    // Natural width: long lines make the list wider and it scrolls sideways.
    let plain = |s: &str| div().flex_none().pr_4().whitespace_nowrap().child(shown_text(s));
    let styled = |s: &str, changed_bg: Hsla| {
        let text = shown_text(s);
        let (colors, changed) = look.map(|l| (l.colors.as_slice(), l.changed.clone())).unwrap_or_default();
        let runs = runs(colors, changed, changed_bg, found, text.len());
        div().flex_none().pr_4().whitespace_nowrap().child(
            SelectableText::new(ElementId::NamedInteger(id.into(), ix as u64), text)
                .document_order(ix as u64)
                .highlights(runs),
        )
    };
    match line {
        DiffLine::Hunk(h) => row
            .bg(theme.muted)
            .text_color(theme.muted_foreground)
            .child(div().w(px(NUMBER_WIDTH * columns as f32)).flex_none())
            .child(plain(h)),
        DiffLine::Context { old, new, text: t } => row
            .cursor_text()
            .child(numbers(Some(*old), Some(*new)))
            .child(sign(" "))
            .child(styled(t, gpui_kit::transparent_black())),
        DiffLine::Added { new, text: t } => row
            .cursor_text()
            .bg(style::added_bg(cx))
            .child(change_bar(style::added_fg(cx)))
            .child(numbers(None, Some(*new)))
            .child(sign("+").text_color(style::added_fg(cx)))
            .child(styled(t, style::added_word_bg(cx))),
        DiffLine::Removed { old, text: t } => row
            .cursor_text()
            .bg(style::removed_bg(cx))
            .child(change_bar(style::removed_fg(cx)))
            .child(numbers(Some(*old), None))
            .child(sign("-").text_color(style::removed_fg(cx)))
            .child(styled(t, style::removed_word_bg(cx))),
        DiffLine::NoNewline => row
            .text_color(theme.muted_foreground)
            .child(div().w(px(NUMBER_WIDTH * columns as f32 + 16.)).flex_none())
            .child(plain("No newline at end of file")),
    }
}

/// Which file a diff line number counts in: the one before the change or the one after.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineSide {
    Old,
    New,
}

/// What a click on a diff's line number does: given its side, the number, and whether Shift
/// was held.
pub type LineNumberClick = std::rc::Rc<dyn Fn(LineSide, u32, bool, &mut Window, &mut App)>;

/// Width of one line-number column of the diff.
const NUMBER_WIDTH: f32 = 44.;

/// Highlight runs for a line `len` bytes long: its syntax colors, `changed_bg` behind the
/// changed part, and the backgrounds of `found` over that; cut where any starts or ends, so runs
/// never overlap.
fn runs(
    colors: &[(Range<usize>, Hsla)],
    changed: Option<Range<usize>>,
    changed_bg: Hsla,
    found: &[(Range<usize>, Hsla)],
    len: usize,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let changed = changed.filter(|c| c.start < c.end && c.end <= len);
    let mut cuts: Vec<usize> = colors.iter().flat_map(|(r, _)| [r.start, r.end]).collect();
    cuts.extend(changed.iter().flat_map(|c| [c.start, c.end]));
    cuts.extend(found.iter().flat_map(|(r, _)| [r.start, r.end]));
    cuts.extend([0, len]);
    cuts.retain(|&c| c <= len);
    cuts.sort_unstable();
    cuts.dedup();
    cuts.windows(2)
        .filter_map(|w| {
            let (a, b) = (w[0], w[1]);
            let color = colors.iter().find(|(r, _)| r.start <= a && b <= r.end).map(|(_, c)| *c);
            let background_color = found
                .iter()
                .find(|(r, _)| r.start <= a && b <= r.end)
                .map(|(_, bg)| *bg)
                .or_else(|| changed.as_ref().filter(|c| c.start <= a && b <= c.end).map(|_| changed_bg));
            (color.is_some() || background_color.is_some())
                .then(|| (a..b, HighlightStyle { color, background_color, ..Default::default() }))
        })
        .collect()
}

/// A hunk's header line with `buttons` (staging it, say) before its text.
pub fn hunk_row(header: &str, buttons: AnyElement, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .h(px(style::row_h(DIFF_ROW_HEIGHT)))
        .w_full()
        .flex()
        .items_center()
        .font_family(MONO)
        .text_sm()
        .bg(theme.muted)
        .text_color(theme.muted_foreground)
        .child(
            div()
                .flex_none()
                .pl_2()
                .pr_3()
                .flex()
                .items_center()
                .gap_1()
                .font_family(theme.font_family.clone())
                .child(buttons),
        )
        .child(div().flex_none().pr_4().whitespace_nowrap().child(header.to_owned()))
}

/// The full-color mark at an added or removed line's left edge, over its line numbers' padding.
fn change_bar(color: Hsla) -> Div {
    div().absolute().left_0().top_0().bottom_0().w(px(3.)).bg(color)
}

fn sign(s: &'static str) -> Div {
    div().w(px(16.)).flex_none().child(s)
}

/// A binary file's change: its sizes before and after and, for a picture, the two pictures side
/// by side.
pub fn binary_view(binary: Option<&BinaryLook>, cx: &App) -> AnyElement {
    let Some(b) = binary else { return note("Binary file", cx) };
    let summary = match (&b.old, &b.new) {
        (Some(old), Some(new)) => format!("Binary file: {} → {}", format_size(old.size), format_size(new.size)),
        (None, Some(new)) => format!("Binary file added: {}", format_size(new.size)),
        (Some(old), None) => format!("Binary file deleted: {}", format_size(old.size)),
        (None, None) => "Binary file".to_owned(),
    };
    let pictured = [&b.old, &b.new].iter().any(|s| s.as_ref().is_some_and(|s| s.picture.is_some()));
    if !pictured {
        return note(summary, cx);
    }
    let theme = cx.theme();
    let (muted, border) = (theme.muted_foreground, theme.border);
    let side = |label: &str, look: &Option<SideLook>| {
        let look = look.as_ref()?;
        let picture = look.picture.clone();
        Some(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(muted)
                        .child(format!("{label} · {}", format_size(look.size))),
                )
                .child(div().flex_1().min_h_0().p_2().rounded(px(6.)).border_1().border_color(border).map(|d| {
                    match picture {
                        Some(picture) => d.child(img(picture).size_full().object_fit(ObjectFit::ScaleDown)),
                        None => d.flex().items_center().justify_center().text_xs().text_color(muted).child("Not shown"),
                    }
                })),
        )
    };
    div()
        .size_full()
        .p_3()
        .flex()
        .gap_3()
        .children(side("Before", &b.old))
        .children(side("After", &b.new))
        .into_any_element()
}

/// A centered note filling the pane (loading, binary file, errors, …).
pub fn note(text: impl Into<SharedString>, cx: &App) -> AnyElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
        .into_any_element()
}

trait WhenSelected {
    fn when_selected(self, selected: bool, color: Hsla) -> Self;
}

impl WhenSelected for Div {
    fn when_selected(self, selected: bool, color: Hsla) -> Self {
        if selected { self.bg(color) } else { self }
    }
}

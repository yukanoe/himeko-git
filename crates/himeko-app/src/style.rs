//! Shared look: fonts and the colors the theme does not provide (diff, change kinds), each in a
//! light and a dark variant.

use chrono::{Local, TimeZone as _};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{App, Hsla, hsla};

/// A monospaced font that ships with the OS.
pub const MONO: &str = if cfg!(windows) {
    "Consolas"
} else if cfg!(target_os = "macos") {
    "Menlo"
} else {
    "DejaVu Sans Mono"
};

pub fn is_dark(cx: &App) -> bool {
    cx.theme().is_dark()
}

/// Backgrounds of added and removed diff lines: a light tint, so a long run (a whole new file)
/// stays easy to read; the bar at the line's left edge carries the full color.
pub fn added_bg(cx: &App) -> Hsla {
    if is_dark(cx) { hsla(140. / 360., 0.5, 0.4, 0.11) } else { hsla(140. / 360., 0.6, 0.45, 0.09) }
}

pub fn removed_bg(cx: &App) -> Hsla {
    if is_dark(cx) { hsla(0., 0.6, 0.5, 0.12) } else { hsla(0., 0.7, 0.55, 0.08) }
}

/// Behind the part of a changed line that differs from its pair: a stronger tint than the line's.
pub fn added_word_bg(cx: &App) -> Hsla {
    if is_dark(cx) { hsla(140. / 360., 0.55, 0.45, 0.32) } else { hsla(140. / 360., 0.6, 0.45, 0.26) }
}

pub fn removed_word_bg(cx: &App) -> Hsla {
    if is_dark(cx) { hsla(0., 0.65, 0.5, 0.34) } else { hsla(0., 0.7, 0.55, 0.24) }
}

pub fn added_fg(cx: &App) -> Hsla {
    if is_dark(cx) { hsla(140. / 360., 0.55, 0.6, 1.) } else { hsla(140. / 360., 0.6, 0.35, 1.) }
}

pub fn removed_fg(cx: &App) -> Hsla {
    if is_dark(cx) { hsla(0., 0.75, 0.68, 1.) } else { hsla(0., 0.65, 0.5, 1.) }
}

pub fn modified_fg(cx: &App) -> Hsla {
    if is_dark(cx) { hsla(38. / 360., 0.85, 0.6, 1.) } else { hsla(38. / 360., 0.85, 0.45, 1.) }
}

/// Compact layout: lower rows and a toolbar of icons only (a setting).
static COMPACT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn compact() -> bool {
    COMPACT.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn set_compact(on: bool) {
    COMPACT.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// A row height as drawn: `normal`, or about 15% lower in the compact layout.
pub fn row_h(normal: f32) -> f32 {
    if compact() { (normal * 0.85).round() } else { normal }
}

/// Show dates relative to now ("3 h ago") in the history; the exact time stays in a tooltip.
static RELATIVE_DATES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn relative_dates() -> bool {
    RELATIVE_DATES.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn set_relative_dates(on: bool) {
    RELATIVE_DATES.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// The history's date column: relative within a week when that is chosen, else exact.
pub fn format_list_time(seconds: i64) -> String {
    if relative_dates() { relative_time(seconds, chrono::Utc::now().timestamp()) } else { format_time(seconds) }
}

/// "just now", "5 min ago", "3 h ago", "2 d ago"; from a week on (or in the future), the date.
pub fn relative_time(seconds: i64, now: i64) -> String {
    let ago = now - seconds;
    match ago {
        i64::MIN..0 => format_time(seconds),
        0..60 => "just now".to_owned(),
        60..3600 => format!("{} min ago", ago / 60),
        3600..86_400 => format!("{} h ago", ago / 3600),
        86_400..604_800 => format!("{} d ago", ago / 86_400),
        _ => Local.timestamp_opt(seconds, 0).single().map_or_else(String::new, |t| t.format("%Y-%m-%d").to_string()),
    }
}

pub fn format_time(seconds: i64) -> String {
    Local.timestamp_opt(seconds, 0).single().map_or_else(String::new, |t| t.format("%Y-%m-%d %H:%M").to_string())
}

/// Folder icons of the file tree.
pub fn folder_fg(cx: &App) -> Hsla {
    if is_dark(cx) { hsla(45. / 360., 0.5, 0.58, 0.9) } else { hsla(42. / 360., 0.65, 0.55, 1.) }
}

/// Corner radius of a selected or hovered list row (rows sit inset from the pane's edges).
pub const ROW_RADIUS: f32 = 5.;

/// Commits to pull (blue) and to push (green), in the sidebar and on the toolbar's buttons.
pub fn pull_color(cx: &App) -> Hsla {
    cx.theme().blue
}

pub fn push_color(cx: &App) -> Hsla {
    cx.theme().green
}

/// A count of commits to push (`↑2`) or pull (`↓3`) as a coloured pill, to see at a glance.
pub fn sync_pill(arrow: &'static str, count: u32, color: Hsla) -> gpui_kit::Div {
    use gpui_kit::{ParentElement as _, Styled as _, div, px};
    div()
        .flex_none()
        .h(px(16.))
        .px(px(5.))
        .rounded(px(8.))
        .bg(color.opacity(0.2))
        .border_1()
        .border_color(color.opacity(0.45))
        .flex()
        .items_center()
        .text_size(px(10.5))
        .font_weight(gpui_kit::FontWeight::BOLD)
        .text_color(color)
        .child(format!("{arrow}{count}"))
}

/// A stable color for a name (an author, a repository): the same name always gets the same hue.
pub fn name_color(name: &str, cx: &App) -> Hsla {
    // FNV-1a: stable across runs and platforms.
    let hash = name.bytes().fold(0x811c_9dc5_u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193));
    let hue = (hash % 360) as f32 / 360.;
    if is_dark(cx) { hsla(hue, 0.45, 0.42, 1.) } else { hsla(hue, 0.5, 0.55, 1.) }
}

/// Up to two letters for an avatar: the first letters of the first two words, else the first
/// letter. Only shown as a badge; the name itself is shown as stored.
pub fn initials(name: &str) -> String {
    let mut words =
        name.split(|c: char| c.is_whitespace() || c == '-' || c == '_' || c == '.').filter(|w| !w.is_empty());
    let first = words.next().and_then(|w| w.chars().find(|c| c.is_alphanumeric()));
    let second = words.next().and_then(|w| w.chars().find(|c| c.is_alphanumeric()));
    match (first, second) {
        (Some(a), Some(b)) => format!("{}{}", a.to_uppercase(), b.to_uppercase()),
        (Some(a), None) => a.to_uppercase().collect(),
        _ => "?".to_owned(),
    }
}

/// A small square with `name`'s initials on its color.
pub fn avatar(name: &str, size: f32, cx: &App) -> gpui_kit::Div {
    use gpui_kit::{ParentElement as _, Styled as _, div, px};
    div()
        .flex_none()
        .size(px(size))
        .rounded(px(size / 4.))
        .bg(name_color(name, cx))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(size * 0.5))
        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
        .text_color(gpui_kit::white())
        .child(initials(name))
}

/// An author's picture (when turned on and downloaded), or the GitHub mark for commits made on
/// github.com, else [`avatar`]'s initials.
/// `on_github`: the repository has a remote on GitHub (pictures are downloaded only then).
pub fn author_avatar(name: &str, email: &str, on_github: bool, size: f32, cx: &App) -> gpui_kit::AnyElement {
    use gpui_kit::{IntoElement as _, ParentElement as _, Styled as _, div, img, px};
    match crate::avatars::for_author(name, email, on_github, cx) {
        crate::avatars::Shown::Picture(image) => {
            img(image).flex_none().size(px(size)).rounded(px(size / 4.)).into_any_element()
        }
        crate::avatars::Shown::GitHubMark => div()
            .flex_none()
            .size(px(size))
            .rounded(px(size / 4.))
            .bg(gpui_kit::rgb(0x24292f))
            .flex()
            .items_center()
            .justify_center()
            .text_color(gpui_kit::white())
            .child(gpui_kit::component::Icon::new(gpui_kit::assets::IconName::Github).size(px(size * 0.7)))
            .into_any_element(),
        crate::avatars::Shown::Initials => avatar(name, size, cx).into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_times() {
        let now = 1_700_000_000;
        assert_eq!(relative_time(now - 10, now), "just now");
        assert_eq!(relative_time(now - 300, now), "5 min ago");
        assert_eq!(relative_time(now - 3 * 3600, now), "3 h ago");
        assert_eq!(relative_time(now - 2 * 86_400, now), "2 d ago");
        assert_eq!(relative_time(now - 30 * 86_400, now).len(), "2023-10-15".len());
    }

    #[test]
    fn initials_of_names() {
        assert_eq!(initials("Ilija Tovilo"), "IT");
        assert_eq!(initials("kirishimayuu"), "K");
        assert_eq!(initials("dependabot[bot]"), "D");
        assert_eq!(initials("php-src"), "PS");
        assert_eq!(initials(""), "?");
    }
}

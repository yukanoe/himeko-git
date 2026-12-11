//! The user's choices, one copy for the whole app: read from the settings file at start, changed
//! by the Settings window (and a few direct controls), saved at once, and drawn by every window.

use gpui_kit::{App, Global};

use crate::appearance::{Accent, Appearance, DarkStyle, ScrollBars, WindowMaterial};
use crate::commit_list::Columns;

const AUTO_FETCH: &str = "auto_fetch_minutes";
const REPO_LIST: &str = "repo_list";
const DATES: &str = "dates";
const STRIPED_ROWS: &str = "striped_rows";
const SURFACE_WASH: &str = "surface_wash";
const COMPACT: &str = "compact";
const FORCE_PUSH: &str = "allow_force_push";
const FORCE_PUSH_DEFAULT: &str = "allow_force_push_default_branch";
const PULL_REBASE: &str = "allow_pull_rebase";
const REBASE: &str = "allow_rebase";
const REBASE_DEFAULT: &str = "allow_rebase_default_branch";
const GRAPH_LANES: &str = "graph_lanes";
const TAGS: &str = "show_tags";
const STASHES: &str = "show_stashes";
const LOCAL_LABELS: &str = "show_local_branch_labels";
const REMOTE_LABELS: &str = "show_remote_branch_labels";
const FULL_TYPESCRIPT: &str = "full_typescript_highlighting";
const SYNTAX_COLORS: &str = "syntax_colors";
const WHOLE_FILE_COLORS: &str = "whole_file_syntax_colors";
const AVATARS: &str = "author_pictures";
const TINT: &str = "background_color";
const PICTURE_OPACITY: &str = "background_picture_opacity";
const CARD_COVER: &str = "background_card_cover";
const PICTURE_BLUR: &str = "background_picture_blur";
const AUTO_UPDATE: &str = "auto_update";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Prefs {
    pub appearance: Appearance,
    pub dark_style: DarkStyle,
    pub accent: Accent,
    pub scroll_bars: ScrollBars,
    pub window_material: WindowMaterial,
    /// How strongly the app's surfaces cover the window material, in percent.
    pub surface_wash: u8,
    /// Lower rows and a toolbar of icons only.
    pub compact: bool,
    /// The history's graph is at most this many lanes wide; commits further right sit in the
    /// last lane, as hollow nodes.
    pub graph_lanes: u16,
    /// Advanced: when a push is rejected, offer to force it (with a lease), after a confirmation.
    pub allow_force_push: bool,
    /// Advanced: allow that on the repository's default branch too.
    pub allow_force_push_default: bool,
    /// Advanced: when a pull cannot fast-forward, offer to rebase, after a confirmation.
    pub allow_pull_rebase: bool,
    /// Advanced: "Rebase onto…" in the branch and commit menus, after a confirmation.
    pub allow_rebase: bool,
    /// Advanced: allow that on the repository's default branch too.
    pub allow_rebase_default: bool,
    /// Tags on the history's rows and in the sidebar.
    pub show_tags: bool,
    /// The stashes in the sidebar.
    pub show_stashes: bool,
    /// Local branch badges on the history's rows (the checked-out branch's always shows).
    pub show_local_labels: bool,
    /// Remote branch badges on the history's rows.
    pub show_remote_labels: bool,
    /// Every other row of the history and the file lists lightly shaded.
    pub striped_rows: bool,
    /// Dates in the history as "3 h ago" rather than the exact time.
    pub relative_dates: bool,
    /// Minutes between automatic fetches (30 at first); 0: never.
    pub auto_fetch_minutes: u32,
    /// The column of opened repositories at the left (hidden by default: the branch box in the
    /// toolbar switches repositories too).
    pub repo_list: bool,
    /// Widths of the history's author and date columns.
    pub columns: Columns,
    /// Performance: color TypeScript diffs with TypeScript's own syntax (some 70 MB each for
    /// .ts and .tsx) instead of JavaScript's.
    pub full_typescript: bool,
    /// Performance: syntax colors in diffs (each language's grammar costs 2 to 30 MB once used).
    pub syntax_colors: bool,
    /// Performance: color a diff's lines as parts of their whole files (reads both versions)
    /// instead of from the diff's own lines.
    pub whole_file_colors: bool,
    /// Authors' pictures from GitHub and Gravatar instead of initials (off: nothing is sent out).
    pub avatars: bool,
    /// A colour over the window's frame (0xRRGGBB, one of `backdrop::TINTS`); none by default.
    pub background_tint: Option<u32>,
    /// How visible the background picture is, in percent (`backdrop::OPACITY_CHOICES`).
    pub picture_opacity: u8,
    /// How much the main card covers the colour and the picture, in percent (100: solid).
    pub card_cover: u8,
    /// How blurred the picture is: an index into `backdrop::BLUR_CHOICES`.
    pub picture_blur: u8,
    /// Download a newer release by itself (on at first); off, a check only tells of it.
    pub auto_update: bool,
}

impl Global for Prefs {}

/// The surface wash at first: the theme's colour clearly there, the desktop still showing.
pub const DEFAULT_WASH: u8 = 60;

/// The widest the history's graph gets, in lanes: at first, and the choices offered.
pub const DEFAULT_GRAPH_LANES: u16 = 12;
pub const GRAPH_LANE_CHOICES: [u16; 8] = [6, 8, 10, 12, 16, 20, 24, 32];

/// The choices offered for the automatic fetch: minutes (0: never), and their labels.
pub const AUTO_FETCH_CHOICES: [(u32, &str); 5] =
    [(0, "Never"), (5, "Every 5 minutes"), (15, "Every 15 minutes"), (30, "Every 30 minutes"), (60, "Every hour")];
/// At first: often enough for the counts of commits to pull to mean something. The fetch asks
/// for nothing and fails quietly (see `Workspace::run_net_with`).
pub const DEFAULT_AUTO_FETCH: u32 = 30;

impl Prefs {
    fn load() -> Self {
        let first = |key| crate::settings::get(key).into_iter().next();
        Self {
            appearance: Appearance::load(),
            dark_style: DarkStyle::load(),
            accent: Accent::load(),
            scroll_bars: ScrollBars::load(),
            window_material: WindowMaterial::load(),
            surface_wash: first(SURFACE_WASH)
                .and_then(|v| v.parse().ok())
                .map(|v: u8| v.min(100))
                .unwrap_or(DEFAULT_WASH),
            compact: first(COMPACT).is_some_and(|v| v == "on"),
            graph_lanes: first(GRAPH_LANES)
                .and_then(|v| v.parse().ok())
                .filter(|v: &u16| GRAPH_LANE_CHOICES.contains(v))
                .unwrap_or(DEFAULT_GRAPH_LANES),
            allow_force_push: first(FORCE_PUSH).is_some_and(|v| v == "on"),
            allow_force_push_default: first(FORCE_PUSH_DEFAULT).is_some_and(|v| v == "on"),
            allow_pull_rebase: first(PULL_REBASE).is_some_and(|v| v == "on"),
            allow_rebase: first(REBASE).is_some_and(|v| v == "on"),
            allow_rebase_default: first(REBASE_DEFAULT).is_some_and(|v| v == "on"),
            show_tags: first(TAGS).is_none_or(|v| v != "hidden"),
            show_stashes: first(STASHES).is_none_or(|v| v != "hidden"),
            show_local_labels: first(LOCAL_LABELS).is_none_or(|v| v != "hidden"),
            show_remote_labels: first(REMOTE_LABELS).is_none_or(|v| v != "hidden"),
            striped_rows: first(STRIPED_ROWS).is_none_or(|v| v != "off"),
            relative_dates: first(DATES).is_none_or(|v| v != "exact"),
            auto_fetch_minutes: first(AUTO_FETCH).and_then(|v| v.parse().ok()).unwrap_or(DEFAULT_AUTO_FETCH),
            repo_list: first(REPO_LIST).is_some_and(|v| v == "shown"),
            columns: Columns::load(),
            full_typescript: first(FULL_TYPESCRIPT).is_some_and(|v| v == "on"),
            syntax_colors: first(SYNTAX_COLORS).is_none_or(|v| v != "off"),
            whole_file_colors: first(WHOLE_FILE_COLORS).is_none_or(|v| v != "off"),
            avatars: first(AVATARS).is_some_and(|v| v == "on"),
            background_tint: first(TINT).and_then(|v| u32::from_str_radix(v.trim_start_matches('#'), 16).ok()),
            picture_opacity: first(PICTURE_OPACITY)
                .and_then(|v| v.parse().ok())
                .filter(|v: &u8| crate::backdrop::OPACITY_CHOICES.iter().any(|(o, _)| o == v))
                .unwrap_or(crate::backdrop::DEFAULT_OPACITY),
            card_cover: first(CARD_COVER)
                .and_then(|v| v.parse().ok())
                .filter(|v| crate::backdrop::CARD_COVER_RANGE.contains(v))
                .unwrap_or(crate::backdrop::DEFAULT_CARD_COVER),
            picture_blur: first(PICTURE_BLUR)
                .and_then(|v| {
                    crate::backdrop::BLUR_CHOICES.iter().position(|(label, _)| label.eq_ignore_ascii_case(&v))
                })
                .unwrap_or(0) as u8,
            auto_update: first(AUTO_UPDATE).is_none_or(|v| v != "off"),
        }
    }

    /// Writes what differs from `old`.
    fn save(&self, old: &Self) {
        let one = |key, value: String| crate::settings::set(key, &[value]);
        if self.appearance != old.appearance {
            self.appearance.save();
        }
        if self.dark_style != old.dark_style {
            self.dark_style.save();
        }
        if self.accent != old.accent {
            self.accent.save();
        }
        if self.scroll_bars != old.scroll_bars {
            self.scroll_bars.save();
        }
        if self.window_material != old.window_material {
            self.window_material.save();
        }
        if self.surface_wash != old.surface_wash {
            one(SURFACE_WASH, self.surface_wash.to_string());
        }
        if self.compact != old.compact {
            one(COMPACT, if self.compact { "on" } else { "off" }.into());
        }
        if self.graph_lanes != old.graph_lanes {
            one(GRAPH_LANES, self.graph_lanes.to_string());
        }
        for (key, new, was) in [
            (FORCE_PUSH, self.allow_force_push, old.allow_force_push),
            (FORCE_PUSH_DEFAULT, self.allow_force_push_default, old.allow_force_push_default),
            (PULL_REBASE, self.allow_pull_rebase, old.allow_pull_rebase),
            (REBASE, self.allow_rebase, old.allow_rebase),
            (REBASE_DEFAULT, self.allow_rebase_default, old.allow_rebase_default),
        ] {
            if new != was {
                one(key, if new { "on" } else { "off" }.into());
            }
        }
        if self.show_tags != old.show_tags {
            one(TAGS, if self.show_tags { "shown" } else { "hidden" }.into());
        }
        if self.show_stashes != old.show_stashes {
            one(STASHES, if self.show_stashes { "shown" } else { "hidden" }.into());
        }
        for (key, new, was) in [
            (LOCAL_LABELS, self.show_local_labels, old.show_local_labels),
            (REMOTE_LABELS, self.show_remote_labels, old.show_remote_labels),
        ] {
            if new != was {
                one(key, if new { "shown" } else { "hidden" }.into());
            }
        }
        if self.striped_rows != old.striped_rows {
            one(STRIPED_ROWS, if self.striped_rows { "on" } else { "off" }.into());
        }
        if self.relative_dates != old.relative_dates {
            one(DATES, if self.relative_dates { "relative" } else { "exact" }.into());
        }
        if self.auto_fetch_minutes != old.auto_fetch_minutes {
            one(AUTO_FETCH, self.auto_fetch_minutes.to_string());
        }
        if self.repo_list != old.repo_list {
            one(REPO_LIST, if self.repo_list { "shown" } else { "hidden" }.into());
        }
        if self.columns != old.columns {
            self.columns.save();
        }
        if self.avatars != old.avatars {
            one(AVATARS, if self.avatars { "on" } else { "off" }.into());
        }
        if self.background_tint != old.background_tint {
            crate::settings::set(
                TINT,
                &self.background_tint.map(|c| format!("#{c:06X}")).into_iter().collect::<Vec<_>>(),
            );
        }
        if self.picture_opacity != old.picture_opacity {
            one(PICTURE_OPACITY, self.picture_opacity.to_string());
        }
        if self.card_cover != old.card_cover {
            one(CARD_COVER, self.card_cover.to_string());
        }
        if self.picture_blur != old.picture_blur {
            let label = crate::backdrop::BLUR_CHOICES.get(self.picture_blur as usize).map_or("Off", |b| b.0);
            one(PICTURE_BLUR, label.to_lowercase());
        }
        if self.syntax_colors != old.syntax_colors {
            one(SYNTAX_COLORS, if self.syntax_colors { "on" } else { "off" }.into());
        }
        if self.whole_file_colors != old.whole_file_colors {
            one(WHOLE_FILE_COLORS, if self.whole_file_colors { "on" } else { "off" }.into());
        }
        if self.full_typescript != old.full_typescript {
            one(FULL_TYPESCRIPT, if self.full_typescript { "on" } else { "off" }.into());
        }
        if self.auto_update != old.auto_update {
            one(AUTO_UPDATE, if self.auto_update { "on" } else { "off" }.into());
        }
    }

    /// Effects outside the windows' drawing: the theme and the date style.
    fn apply(&self, cx: &mut App) {
        crate::appearance::apply(self, cx);
        crate::style::set_relative_dates(self.relative_dates);
        crate::style::set_compact(self.compact);
        crate::diff_view::set_full_typescript(self.full_typescript);
        crate::diff_view::set_syntax_colors(self.syntax_colors);
        crate::diff_view::set_whole_file_colors(self.whole_file_colors);
    }

    fn looks_different(&self, old: &Self) -> bool {
        (self.appearance, self.dark_style, self.accent, self.scroll_bars, self.relative_dates, self.compact)
            != (old.appearance, old.dark_style, old.accent, old.scroll_bars, old.relative_dates, old.compact)
            || (self.full_typescript, self.syntax_colors, self.whole_file_colors)
                != (old.full_typescript, old.syntax_colors, old.whole_file_colors)
    }
}

/// Reads the saved choices and applies them; first thing after GPUI Kit's own `init`.
pub fn init(cx: &mut App) {
    let prefs = Prefs::load();
    prefs.apply(cx);
    cx.set_global(prefs);
}

pub fn get(cx: &App) -> Prefs {
    *cx.global::<Prefs>()
}

/// Changes the choices, saves what changed and redraws every window.
pub fn update(cx: &mut App, change: impl FnOnce(&mut Prefs)) {
    let old = get(cx);
    let mut new = old;
    change(&mut new);
    if new == old {
        return;
    }
    new.save(&old);
    cx.set_global(new);
    if new.looks_different(&old) {
        new.apply(cx);
    }
    if new.window_material != old.window_material {
        crate::chrome::apply_material(cx);
    }
    if new.picture_blur != old.picture_blur {
        crate::backdrop::reload(cx);
    }
    cx.refresh_windows();
}

/// Changes the choices for now, without saving (a column edge being dragged); [`save_columns`]
/// writes them when the drag ends.
pub fn update_unsaved(cx: &mut App, change: impl FnOnce(&mut Prefs)) {
    change(cx.global_mut::<Prefs>());
    cx.refresh_windows();
}

/// Saves the column widths (after a drag).
pub fn save_columns(cx: &App) {
    get(cx).columns.save();
}

/// The OS switched between light and dark: follow it while the theme is System.
pub fn system_appearance_changed(cx: &mut App) {
    let p = get(cx);
    if p.appearance == Appearance::System {
        crate::appearance::apply(&p, cx);
    }
}

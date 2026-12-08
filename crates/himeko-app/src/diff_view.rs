//! A diff as the app shows it: git's lines plus, worked out off the UI thread when it is read,
//! syntax colors for each line and the part of a changed line that differs from its pair.

use std::ops::Range;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::{Hsla, Rgba};
use himeko_core::diff::{DiffLine, FileDiff};
use syntect::easy::HighlightLines;
use syntect::highlighting::Theme;
use syntect::parsing::SyntaxSet;
use two_face::theme::EmbeddedThemeName;

/// Lines longer than this are left uncolored (minified files): coloring them is slow and shows
/// little.
const LONGEST_COLORED_LINE: usize = 2_000;
/// Diffs with more lines than this are left uncolored, so a huge one still opens at once.
const MOST_COLORED_LINES: usize = 20_000;

pub struct ShownDiff {
    /// The file's path in the repository (`/`-separated), as clicking a line number copies it.
    pub path: String,
    pub diff: FileDiff,
    /// Per line of a text diff (empty otherwise): what to draw over its text.
    pub lines: Vec<LineLook>,
    /// Whether any line has an old (or new) line number: a new file has no old side, a deleted
    /// one no new side, and the column for that side is left out.
    pub old_side: bool,
    pub new_side: bool,
}

#[derive(Default)]
pub struct LineLook {
    /// Colored runs of the line's text as shown ([`shown_text`]), in order, not overlapping.
    pub colors: Vec<(Range<usize>, Hsla)>,
    /// For a removed line paired with an added one (or the other way round): the part that
    /// differs, when the two share a beginning or an end.
    pub changed: Option<Range<usize>>,
}

/// The text of a diff line as drawn: tabs as four spaces.
pub fn shown_text(text: &str) -> String {
    text.replace('\t', "    ")
}

/// Colors and changed parts for `diff` of the file at `path`, in the dark or light palette.
pub fn decorate(path: &str, diff: FileDiff, dark: bool) -> ShownDiff {
    let FileDiff::Text(lines) = &diff else {
        return ShownDiff { path: path.to_owned(), diff, lines: Vec::new(), old_side: true, new_side: true };
    };
    let old_side = lines.iter().any(|l| matches!(l, DiffLine::Context { .. } | DiffLine::Removed { .. }));
    let new_side = lines.iter().any(|l| matches!(l, DiffLine::Context { .. } | DiffLine::Added { .. }));
    let mut looks: Vec<LineLook> = lines.iter().map(|_| LineLook::default()).collect();
    if lines.len() <= MOST_COLORED_LINES && SYNTAX_COLORS.load(Ordering::Relaxed) {
        color(path, lines, dark, &mut looks);
    }
    mark_changes(lines, &mut looks);
    ShownDiff { path: path.to_owned(), diff, lines: looks, old_side, new_side }
}

/// Whether TypeScript is colored with its own syntax. Off, `.ts`, `.tsx`, `.mts` and `.cts`
/// files use JavaScript's: TypeScript's grammar compiles to some 70 MB of regexes per variant
/// (JavaScript's to 20 MB), kept until the app quits, for colors that differ little in a diff.
static FULL_TYPESCRIPT: AtomicBool = AtomicBool::new(false);

pub fn set_full_typescript(on: bool) {
    FULL_TYPESCRIPT.store(on, Ordering::Relaxed);
}

/// Whether diffs get syntax colors at all. Off, no grammar is ever loaded.
static SYNTAX_COLORS: AtomicBool = AtomicBool::new(true);

pub fn set_syntax_colors(on: bool) {
    SYNTAX_COLORS.store(on, Ordering::Relaxed);
}

/// The extension a file is colored by: its own, or JavaScript's for TypeScript (see above).
fn syntax_extension(extension: &str) -> &str {
    match extension {
        "ts" | "mts" | "cts" | "tsx" if !FULL_TYPESCRIPT.load(Ordering::Relaxed) => "js",
        _ => extension,
    }
}

fn syntaxes() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    SET.get_or_init(two_face::syntax::extra_newlines)
}

fn theme(dark: bool) -> &'static Theme {
    static DARK: OnceLock<Theme> = OnceLock::new();
    static LIGHT: OnceLock<Theme> = OnceLock::new();
    let (cell, name) =
        if dark { (&DARK, EmbeddedThemeName::OneHalfDark) } else { (&LIGHT, EmbeddedThemeName::OneHalfLight) };
    cell.get_or_init(|| two_face::theme::extra().get(name).clone())
}

/// Syntax colors, read side by side: the old file's lines (context and removed) through one
/// parser, the new file's (context and added) through another, so a construct opened on one side
/// only does not color the other.
fn color(path: &str, lines: &[DiffLine], dark: bool, looks: &mut [LineLook]) {
    let set = syntaxes();
    let name = path.rsplit('/').next().unwrap_or(path);
    let extension = name.rsplit_once('.').map(|(_, e)| e).unwrap_or(name);
    // By the name's extension, the whole name (`Dockerfile`), else the file's first line when the
    // diff shows it (a shebang such as `#!/usr/bin/env python3`, an XML declaration…).
    let first_line = lines.iter().find_map(|l| match l {
        DiffLine::Context { old: 1, text, .. } | DiffLine::Context { new: 1, text, .. } => Some(text),
        DiffLine::Added { new: 1, text } | DiffLine::Removed { old: 1, text } => Some(text),
        _ => None,
    });
    let Some(syntax) = set
        .find_syntax_by_extension(syntax_extension(extension))
        .or_else(|| set.find_syntax_by_extension(name))
        .or_else(|| first_line.and_then(|l| set.find_syntax_by_first_line(l)))
    else {
        return;
    };
    if syntax.name == "Plain Text" {
        return;
    }
    let theme = theme(dark);
    let mut old = HighlightLines::new(syntax, theme);
    let mut new = HighlightLines::new(syntax, theme);
    for (line, look) in lines.iter().zip(looks.iter_mut()) {
        let (text, sides): (&str, [Option<&mut HighlightLines>; 2]) = match line {
            DiffLine::Context { text, .. } => (text, [Some(&mut new), Some(&mut old)]),
            DiffLine::Added { text, .. } => (text, [Some(&mut new), None]),
            DiffLine::Removed { text, .. } => (text, [Some(&mut old), None]),
            DiffLine::Hunk(_) | DiffLine::NoNewline => continue,
        };
        let shown = shown_text(text);
        if shown.len() > LONGEST_COLORED_LINE {
            continue;
        }
        let with_newline = format!("{shown}\n");
        let [first, second] = sides;
        // A context line moves both parsers on; its colors come from the new side.
        if let Some(other) = second {
            let _ = other.highlight_line(&with_newline, set);
        }
        let Some(highlighter) = first else { continue };
        let Ok(regions) = highlighter.highlight_line(&with_newline, set) else { continue };
        let mut at = 0;
        for (style, piece) in regions {
            let end = (at + piece.len()).min(shown.len());
            if end > at {
                let c = style.foreground;
                let rgba = Rgba { r: c.r as f32 / 255., g: c.g as f32 / 255., b: c.b as f32 / 255., a: 1. };
                look.colors.push((at..end, rgba.into()));
            }
            at += piece.len();
        }
    }
}

/// Pairs each run of removed lines with the run of added lines right after it, line by line,
/// and marks in each pair the part between what the two lines share at the start and the end.
fn mark_changes(lines: &[DiffLine], looks: &mut [LineLook]) {
    let mut ix = 0;
    while ix < lines.len() {
        let removed_start = ix;
        while ix < lines.len() && matches!(lines[ix], DiffLine::Removed { .. }) {
            ix += 1;
        }
        let added_start = ix;
        while ix < lines.len() && matches!(lines[ix], DiffLine::Added { .. }) {
            ix += 1;
        }
        let pairs = (added_start - removed_start).min(ix - added_start);
        for k in 0..pairs {
            let (DiffLine::Removed { text: a, .. }, DiffLine::Added { text: b, .. }) =
                (&lines[removed_start + k], &lines[added_start + k])
            else {
                continue;
            };
            if let Some((old, new)) = changed_parts(&shown_text(a), &shown_text(b)) {
                looks[removed_start + k].changed = Some(old);
                looks[added_start + k].changed = Some(new);
            }
        }
        if ix == removed_start {
            ix += 1; // neither removed nor added
        }
    }
}

/// The byte ranges of `a` and `b` between their common beginning and common end; `None` when
/// they share neither (the whole line changed) or nothing differs.
fn changed_parts(a: &str, b: &str) -> Option<(Range<usize>, Range<usize>)> {
    let prefix: usize = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).map(|(x, _)| x.len_utf8()).sum();
    let (a_rest, b_rest) = (&a[prefix..], &b[prefix..]);
    let suffix: usize =
        a_rest.chars().rev().zip(b_rest.chars().rev()).take_while(|(x, y)| x == y).map(|(x, _)| x.len_utf8()).sum();
    if prefix + suffix == 0 || (prefix + suffix == a.len() && a.len() == b.len()) {
        return None;
    }
    Some((prefix..a.len() - suffix, prefix..b.len() - suffix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typescript_falls_back_to_javascript() {
        let set = syntaxes();
        for ext in ["ts", "mts", "cts", "tsx"] {
            let name = &set.find_syntax_by_extension(syntax_extension(ext)).unwrap().name;
            assert_eq!(name, "JavaScript", "{ext}");
        }
        assert!(set.find_syntax_by_extension("ts").unwrap().name.contains("TypeScript"));
    }

    #[test]
    fn changed_part_between_shared_ends() {
        assert_eq!(changed_parts("let x = 1;", "let x = 42;"), Some((8..9, 8..10)));
        assert_eq!(changed_parts("abc", "xyz"), None);
        assert_eq!(changed_parts("same", "same"), None);
        // Only added text: an empty range on the old side.
        assert_eq!(changed_parts("f(a)", "f(a, b)"), Some((3..3, 3..6)));
        // Multi-byte characters stay whole.
        assert_eq!(changed_parts("é1é", "é22é"), Some((2..3, 2..4)));
    }

    #[test]
    fn pairs_removed_with_added_lines() {
        let lines = vec![
            DiffLine::Removed { old: 1, text: "let a = 1;".into() },
            DiffLine::Removed { old: 2, text: "gone".into() },
            DiffLine::Added { new: 1, text: "let a = 2;".into() },
            DiffLine::Context { old: 3, new: 2, text: "x".into() },
        ];
        let d = decorate("x.rs", FileDiff::Text(lines), true);
        assert_eq!(d.lines[0].changed, Some(8..9));
        assert_eq!(d.lines[1].changed, None);
        assert_eq!(d.lines[2].changed, Some(8..9));
        assert!(d.old_side && d.new_side);
    }

    #[test]
    fn colors_rust_and_knows_one_sided_diffs() {
        let lines = vec![DiffLine::Added { new: 1, text: "fn main() {}".into() }];
        let d = decorate("src/main.rs", FileDiff::Text(lines), true);
        assert!(d.lines[0].colors.len() > 1, "{:?}", d.lines[0].colors);
        assert!(d.lines[0].colors.iter().all(|(r, _)| r.end <= "fn main() {}".len()));
        assert!(!d.old_side && d.new_side);
        // No extension: the shebang tells.
        let script = vec![
            DiffLine::Added { new: 1, text: "#!/usr/bin/env python3".into() },
            DiffLine::Added { new: 2, text: "def main(): return 1".into() },
        ];
        let d = decorate("bin/deploy", FileDiff::Text(script), true);
        assert!(d.lines[1].colors.len() > 1, "{:?}", d.lines[1].colors);
        let plain =
            decorate("notes.unknownext", FileDiff::Text(vec![DiffLine::Added { new: 1, text: "x".into() }]), true);
        assert!(plain.lines[0].colors.is_empty());
    }
}

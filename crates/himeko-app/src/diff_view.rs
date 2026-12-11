//! A diff as the app shows it: git's lines plus, worked out off the UI thread when it is read,
//! syntax colors for each line and the part of a changed line that differs from its pair.

use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use gpui_kit::{Hsla, Image, ImageFormat, Rgba};
use himeko_core::binary::{self, Side};
use himeko_core::diff::{DiffLine, FileDiff};
use himeko_core::repo::Repository;
use syntect::easy::HighlightLines;
use syntect::highlighting::Theme;
use syntect::parsing::{Scope, SyntaxReference, SyntaxSet};
use two_face::theme::EmbeddedThemeName;

/// Lines longer than this are left uncolored (minified files): coloring them is slow and shows
/// little.
const LONGEST_COLORED_LINE: usize = 2_000;
/// Diffs with more lines than this are left uncolored, so a huge one still opens at once.
const MOST_COLORED_LINES: usize = 20_000;
/// Versions larger than this are not read whole to color a diff: only its own lines are.
const LARGEST_READ_FILE: u64 = 2 << 20;
/// Nor are files whose diff reaches past this line: parsing everything above it costs too much.
const DEEPEST_READ_LINE: usize = 50_000;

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
    /// Of a binary file: its versions' sizes and, for a picture, the pictures.
    pub binary: Option<BinaryLook>,
}

/// The two versions of a binary file as shown; `None` for a side the change does not have.
pub struct BinaryLook {
    pub old: Option<SideLook>,
    pub new: Option<SideLook>,
}

pub struct SideLook {
    pub size: u64,
    /// The picture, when the file is one in a format that can be drawn.
    pub picture: Option<Arc<Image>>,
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

/// How many columns of the monospace font a diff line takes as drawn: a tab four, a wide
/// character (Chinese, Japanese, Korean, most emoji) two.
pub fn shown_columns(text: &str) -> usize {
    use unicode_width::UnicodeWidthChar as _;
    text.chars().map(|c| if c == '\t' { 4 } else { c.width().unwrap_or(0) }).sum()
}

/// Colors and changed parts for `diff` of the file at `path`, in the dark or light palette, from
/// the diff's own lines.
#[cfg(test)]
pub fn decorate(path: &str, diff: FileDiff, dark: bool) -> ShownDiff {
    decorate_with(path, diff, dark, || [None, None])
}

/// Colors and changed parts, with the whole text of the old and new versions when `versions` can read them,
/// so a line is colored as part of its file (inside a `<script>`, a comment, after `<?php`…).
fn decorate_with(path: &str, diff: FileDiff, dark: bool, versions: impl FnOnce() -> [Option<String>; 2]) -> ShownDiff {
    let FileDiff::Text(lines) = &diff else {
        return ShownDiff {
            path: path.to_owned(),
            diff,
            lines: Vec::new(),
            old_side: true,
            new_side: true,
            binary: None,
        };
    };
    let old_side = lines.iter().any(|l| matches!(l, DiffLine::Context { .. } | DiffLine::Removed { .. }));
    let new_side = lines.iter().any(|l| matches!(l, DiffLine::Context { .. } | DiffLine::Added { .. }));
    let mut looks: Vec<LineLook> = lines.iter().map(|_| LineLook::default()).collect();
    if lines.len() <= MOST_COLORED_LINES && SYNTAX_COLORS.load(Ordering::Relaxed) {
        color(path, lines, dark, versions, &mut looks);
    }
    mark_changes(lines, &mut looks);
    ShownDiff { path: path.to_owned(), diff, lines: looks, old_side, new_side, binary: None }
}

/// [`decorate`] for the change of a file whose versions are read from `sides`: a text one is
/// colored from their whole text, a binary one shows their sizes (and a picture, the pictures).
pub fn decorate_file(path: &str, diff: FileDiff, dark: bool, repo: &Repository, sides: (Side, Side)) -> ShownDiff {
    let binary = matches!(diff, FileDiff::Binary)
        .then(|| binary_look(binary::load(repo, sides.clone(), binary::is_picture(path))));
    let versions = || [&sides.0, &sides.1].map(|side| binary::read_text(repo, side, LARGEST_READ_FILE));
    ShownDiff { binary, ..decorate_with(path, diff, dark, versions) }
}

fn binary_look(change: binary::BinaryChange) -> BinaryLook {
    let side = |v: Option<binary::Version>| {
        v.map(|v| SideLook {
            size: v.size,
            picture: v.bytes.and_then(|bytes| {
                let format = picture_format(&bytes)?;
                Some(Arc::new(Image::from_bytes(format, bytes)))
            }),
        })
    };
    BinaryLook { old: side(change.old), new: side(change.new) }
}

/// The format of a picture, from its first bytes; `None` for one that is not drawn.
fn picture_format(bytes: &[u8]) -> Option<ImageFormat> {
    Some(match bytes {
        [0x89, b'P', b'N', b'G', ..] => ImageFormat::Png,
        [0xFF, 0xD8, ..] => ImageFormat::Jpeg,
        [b'G', b'I', b'F', b'8', ..] => ImageFormat::Gif,
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => ImageFormat::Webp,
        [b'B', b'M', ..] => ImageFormat::Bmp,
        [0, 0, 1, 0, ..] => ImageFormat::Ico,
        _ => return None,
    })
}

/// A size in bytes as people read it: 812 B, 14.2 KB, 3.1 MB.
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut size = bytes as f64 / 1024.;
    let mut unit = 0;
    while size >= 1024. && unit + 1 < UNITS.len() {
        size /= 1024.;
        unit += 1;
    }
    format!("{size:.1} {}", UNITS[unit])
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

/// Whether a diff's lines are colored as parts of their whole files. Off, both versions are never
/// read and lines are colored from the diff alone: a hunk that starts inside a comment, a
/// `<script>` or a PHP file's code past `<?php` may then look wrong.
static WHOLE_FILE_COLORS: AtomicBool = AtomicBool::new(true);

pub fn set_whole_file_colors(on: bool) {
    WHOLE_FILE_COLORS.store(on, Ordering::Relaxed);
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

/// Syntax colors. With both versions' text at hand, each line is colored as part of its whole
/// file ([`color_from_files`]); otherwise from the diff's own lines ([`color_from_diff`]).
fn color(
    path: &str,
    lines: &[DiffLine],
    dark: bool,
    versions: impl FnOnce() -> [Option<String>; 2],
    looks: &mut [LineLook],
) {
    let set = syntaxes();
    let name = path.rsplit('/').next().unwrap_or(path);
    let extension = name.rsplit_once('.').map(|(_, e)| e).unwrap_or(name);
    let by_name =
        set.find_syntax_by_extension(syntax_extension(extension)).or_else(|| set.find_syntax_by_extension(name));
    let diff_first_line = lines.iter().find_map(|l| match l {
        DiffLine::Context { old: 1, text, .. } | DiffLine::Context { new: 1, text, .. } => Some(text.as_str()),
        DiffLine::Added { new: 1, text } | DiffLine::Removed { old: 1, text } => Some(text.as_str()),
        _ => None,
    });
    let [old_text, new_text] = if WHOLE_FILE_COLORS.load(Ordering::Relaxed) { versions() } else { [None, None] };
    // By the name's extension, the whole name (`Dockerfile`), else the file's first line (a
    // shebang such as `#!/usr/bin/env python3`, an XML declaration…), from the diff or the file.
    let file_first_line = || new_text.as_deref().or(old_text.as_deref()).and_then(|t| t.lines().next());
    let Some(syntax) =
        by_name.or_else(|| diff_first_line.or_else(file_first_line).and_then(|l| set.find_syntax_by_first_line(l)))
    else {
        return;
    };
    if syntax.name == "Plain Text" {
        return;
    }
    let theme = theme(dark);
    if color_from_files(syntax, lines, [old_text.as_deref(), new_text.as_deref()], theme, looks) {
        return;
    }
    // Without the file's start, PHP's grammar would take the lines for HTML until a `<?php` it
    // never sees: read them as PHP code, unless the file is a template or the diff shows line 1.
    let php_source = (syntax.scope == Scope::new("embedding.php").unwrap()
        && diff_first_line.is_none()
        && !extension.eq_ignore_ascii_case("phtml"))
    .then(|| set.find_syntax_by_scope(Scope::new("source.php").unwrap()))
    .flatten();
    color_from_diff(php_source.unwrap_or(syntax), lines, theme, looks);
}

/// Where a shown line's colors come from in [`color_from_files`]: its line (0-based) in the old
/// (0) or new (1) version.
type Source = (usize, usize);

/// Colors each line as part of the whole version it is from, parsing each version from its first
/// line down to the last one the diff shows. False, coloring nothing, when a version the diff
/// needs is missing, too long to parse, or not the text the diff shows (a file changed since the
/// diff was read, a filter such as `textconv`…).
fn color_from_files(
    syntax: &SyntaxReference,
    lines: &[DiffLine],
    texts: [Option<&str>; 2],
    theme: &Theme,
    looks: &mut [LineLook],
) -> bool {
    let files: [Vec<&str>; 2] = texts.map(|t| t.map(|t| t.lines().collect()).unwrap_or_default());
    let at = |side: usize, number: u32, text: &str| -> Option<Source> {
        let ix = (number as usize).checked_sub(1)?;
        (files[side].get(ix) == Some(&text)).then_some((side, ix))
    };
    // A context line takes the new version's colors, as in `color_from_diff`, or the old one's
    // when the diff shows the old text (`--ignore-all-space` hides a whitespace change).
    let mut sources: Vec<Option<Source>> = Vec::with_capacity(lines.len());
    for line in lines {
        let source = match line {
            DiffLine::Context { old, new, text } => at(1, *new, text).or_else(|| at(0, *old, text)),
            DiffLine::Added { new, text } => at(1, *new, text),
            DiffLine::Removed { old, text } => at(0, *old, text),
            DiffLine::Hunk(_) | DiffLine::NoNewline => {
                sources.push(None);
                continue;
            }
        };
        let Some(source) = source else { return false };
        sources.push(Some(source));
    }
    let mut deepest = [0usize; 2];
    for &(side, ix) in sources.iter().flatten() {
        deepest[side] = deepest[side].max(ix + 1);
    }
    let fits = |side: usize| {
        deepest[side] <= DEEPEST_READ_LINE
            && files[side][..deepest[side]].iter().all(|l| shown_text(l).len() <= LONGEST_COLORED_LINE)
    };
    if !fits(0) || !fits(1) {
        return false;
    }
    let set = syntaxes();
    // Each version's lines' colors, down to the deepest line shown.
    let colored: [Vec<Vec<(Range<usize>, Hsla)>>; 2] = [0, 1].map(|side| {
        let mut highlighter = HighlightLines::new(syntax, theme);
        files[side][..deepest[side]].iter().map(|line| paint(&mut highlighter, &shown_text(line), set)).collect()
    });
    for (source, look) in sources.into_iter().zip(looks.iter_mut()) {
        if let Some((side, ix)) = source {
            look.colors = colored[side][ix].clone();
        }
    }
    true
}

/// Colors read from the diff's lines alone, side by side: the old file's lines (context and
/// removed) through one parser, the new file's (context and added) through another, so a
/// construct opened on one side only does not color the other.
fn color_from_diff(syntax: &SyntaxReference, lines: &[DiffLine], theme: &Theme, looks: &mut [LineLook]) {
    let set = syntaxes();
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
        let [first, second] = sides;
        // A context line moves both parsers on; its colors come from the new side.
        if let Some(other) = second {
            paint(other, &shown, set);
        }
        if let Some(highlighter) = first {
            look.colors = paint(highlighter, &shown, set);
        }
    }
}

/// The colored runs of `shown` (a line as drawn) as `highlighter` reads it, moving it on a line.
fn paint(highlighter: &mut HighlightLines, shown: &str, set: &SyntaxSet) -> Vec<(Range<usize>, Hsla)> {
    let with_newline = format!("{shown}\n");
    let Ok(regions) = highlighter.highlight_line(&with_newline, set) else { return Vec::new() };
    let mut colors = Vec::new();
    let mut at = 0;
    for (style, piece) in regions {
        let end = (at + piece.len()).min(shown.len());
        if end > at {
            let c = style.foreground;
            let rgba = Rgba { r: c.r as f32 / 255., g: c.g as f32 / 255., b: c.b as f32 / 255., a: 1. };
            colors.push((at..end, rgba.into()));
        }
        at += piece.len();
    }
    colors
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
    fn sizes_and_picture_formats() {
        assert_eq!(format_size(812), "812 B");
        assert_eq!(format_size(14_540), "14.2 KB");
        assert_eq!(format_size(3 << 20), "3.0 MB");
        assert_eq!(picture_format(&[0x89, b'P', b'N', b'G', 1]), Some(ImageFormat::Png));
        assert_eq!(picture_format(&[0, 0, 1, 0, 1, 0]), Some(ImageFormat::Ico));
        assert_eq!(picture_format(b"\x00\x00\x00 ftypmp42"), None);
    }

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

    /// The colors of the added line in a one-hunk diff of `path` that adds `added` after the
    /// first `above` lines of `file`, colored from the diff alone or (with `whole`) from the file.
    fn colors_of_added(path: &str, file: &str, above: usize, added: &str, whole: bool) -> Vec<(Range<usize>, Hsla)> {
        let old: Vec<&str> = file.lines().collect();
        let mut new = old.clone();
        new.insert(above, added);
        let mut lines = vec![DiffLine::Hunk(format!("@@ -{0} +{0},2 @@", above))];
        lines.push(DiffLine::Context { old: above as u32, new: above as u32, text: old[above - 1].into() });
        lines.push(DiffLine::Added { new: above as u32 + 1, text: added.into() });
        let (old_text, new_text) = (old.join("\n") + "\n", new.join("\n") + "\n");
        let versions = || if whole { [Some(old_text), Some(new_text)] } else { [None, None] };
        decorate_with(path, FileDiff::Text(lines), true, versions).lines.swap_remove(2).colors
    }

    fn distinct_colors(colors: &[(Range<usize>, Hsla)]) -> usize {
        let mut seen: Vec<Hsla> = Vec::new();
        for (_, c) in colors {
            if !seen.contains(c) {
                seen.push(*c);
            }
        }
        seen.len()
    }

    #[test]
    fn php_without_its_opening_tag_is_colored_as_code() {
        let file = "<?php\n\nclass A\n{\n    public $a;\n}\n";
        let added = "    public function f(array $x): int { return 1; }";
        // From the diff alone, read as PHP code all the same; from the file, too.
        assert!(distinct_colors(&colors_of_added("src/A.php", file, 4, added, false)) > 2);
        assert!(distinct_colors(&colors_of_added("src/A.php", file, 4, added, true)) > 2);
    }

    #[test]
    fn a_line_is_colored_as_part_of_its_file() {
        // Inside a Vue component's <script>: JavaScript, not HTML text.
        let vue = "<template>\n  <p>hi</p>\n</template>\n<script>\nexport default {\n  data() {\n";
        let added = "    const total = items.length + 1;";
        assert!(distinct_colors(&colors_of_added("C.vue", vue, 6, added, false)) <= 1);
        assert!(distinct_colors(&colors_of_added("C.vue", vue, 6, added, true)) > 2);
        // Inside a block comment opened above the hunk: one color, the comment's.
        let rust = "/*\n notes\n more\n";
        let added = "fn main() { let x = 1; }";
        assert!(distinct_colors(&colors_of_added("a.rs", rust, 3, added, false)) > 1);
        assert_eq!(distinct_colors(&colors_of_added("a.rs", rust, 3, added, true)), 1);
    }

    #[test]
    fn a_version_unlike_the_diff_is_not_used() {
        let rust = "/*\n notes\n more\n";
        let lines = vec![
            DiffLine::Hunk("@@ -3 +3,2 @@".into()),
            DiffLine::Context { old: 3, new: 3, text: " more".into() },
            DiffLine::Added { new: 4, text: "fn main() { let x = 1; }".into() },
        ];
        // The new version read is not what the diff shows: colored from the diff alone.
        let versions = || [Some(rust.to_owned()), Some(rust.to_owned())];
        let d = decorate_with("a.rs", FileDiff::Text(lines), true, versions);
        assert!(distinct_colors(&d.lines[2].colors) > 1);
    }

    #[test]
    fn columns_as_drawn() {
        assert_eq!(shown_columns("abc"), 3);
        assert_eq!(shown_columns("\tx"), 5);
        // Three bytes each, two columns each: wider than a longer line of ASCII bytes would say.
        assert_eq!(shown_columns("予約の取り消し"), 14);
        assert!(shown_columns("// 予約の取り消し") > shown_columns("x".repeat(15).as_str()));
    }
}

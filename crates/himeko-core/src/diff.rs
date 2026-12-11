//! A file's diff in a commit, parsed from git's unified diff for a read-only view.

use anyhow::Result;

use crate::details::{ChangeKind, CommitDetails, FileChange};
use crate::git;
use crate::repo::Repository;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffLine {
    /// `@@ -a,b +c,d @@ context`, shown as a separator.
    Hunk(String),
    Context {
        old: u32,
        new: u32,
        text: String,
    },
    Added {
        new: u32,
        text: String,
    },
    Removed {
        old: u32,
        text: String,
    },
    /// `\ No newline at end of file`.
    NoNewline,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileDiff {
    Text(Vec<DiffLine>),
    Binary,
    /// No content change: a pure rename, or only the mode changed.
    Empty,
}

/// How a diff is read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// Lines that differ only in whitespace are not changes (`git diff -w`).
    pub ignore_whitespace: bool,
    /// The whole file around the changes, in one hunk, instead of three lines of context.
    pub whole_file: bool,
}

/// Context lines asked of git for a whole file: more than any file shown has.
const WHOLE_FILE_CONTEXT: &str = "--unified=1000000";

/// The diff of `file` in commit `id` against `base` (its first parent; `None` for a root commit).
pub fn load(repo: &Repository, base: Option<&str>, id: &str, file: &FileChange, options: Options) -> Result<FileDiff> {
    let mut args: Vec<&str> = match base {
        Some(base) => vec!["diff", "--no-color", "--no-ext-diff", "-M", base, id],
        None => vec!["show", "--format=", "--no-color", "--no-ext-diff", "-M", id],
    };
    if options.ignore_whitespace {
        args.push("--ignore-all-space");
    }
    if options.whole_file {
        args.push(WHOLE_FILE_CONTEXT);
    }
    args.push("--");
    if let Some(old) = &file.old_path {
        args.push(old);
    }
    args.push(&file.path);
    Ok(parse(&git::run(Some(&repo.root), args)?))
}

/// The diff of `file` as `details` lists it: against the commit's first parent, or, for a
/// stash's untracked file, the whole file as added.
pub fn of(repo: &Repository, details: &CommitDetails, file: &FileChange, options: Options) -> Result<FileDiff> {
    match (&details.untracked_commit, file.kind) {
        (Some(untracked), ChangeKind::Untracked) => load(repo, None, untracked, file, options),
        _ => load(repo, details.base(), &details.id, file, options),
    }
}

pub fn parse(out: &str) -> FileDiff {
    let mut lines = Vec::new();
    let (mut old, mut new) = (0u32, 0u32);
    let mut in_hunk = false;
    for line in out.lines() {
        if let Some(header) = line.strip_prefix("@@") {
            (old, new) = parse_hunk_start(header).unwrap_or((0, 0));
            in_hunk = true;
            lines.push(DiffLine::Hunk(line.to_owned()));
        } else if !in_hunk {
            // File headers: diff --git, index, ---/+++, rename from/to, …
            if line.starts_with("Binary files ") || line.starts_with("GIT binary patch") {
                return FileDiff::Binary;
            }
        } else if let Some(text) = line.strip_prefix('+') {
            lines.push(DiffLine::Added { new, text: text.to_owned() });
            new += 1;
        } else if let Some(text) = line.strip_prefix('-') {
            lines.push(DiffLine::Removed { old, text: text.to_owned() });
            old += 1;
        } else if line.starts_with('\\') {
            lines.push(DiffLine::NoNewline);
        } else if line.starts_with("diff --git ") {
            in_hunk = false; // a second file (should not happen with one path)
        } else {
            let text = line.strip_prefix(' ').unwrap_or(line);
            lines.push(DiffLine::Context { old, new, text: text.to_owned() });
            old += 1;
            new += 1;
        }
    }
    if lines.is_empty() { FileDiff::Empty } else { FileDiff::Text(lines) }
}

/// ` -12,7 +12,8 @@ …` → (12, 12). A missing count (`-3 +3`) is fine.
fn parse_hunk_start(header: &str) -> Option<(u32, u32)> {
    let mut parts = header.split_whitespace();
    let old = parts.next()?.strip_prefix('-')?.split(',').next()?.parse().ok()?;
    let new = parts.next()?.strip_prefix('+')?.split(',').next()?.parse().ok()?;
    Some((old, new))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "diff --git a/a.txt b/a.txt
index 1111111..2222222 100644
--- a/a.txt
+++ b/a.txt
@@ -1,3 +1,3 @@ fn main()
 one
-two
+TWO
 three
\\ No newline at end of file
";

    #[test]
    fn parses_hunks_with_line_numbers() {
        let FileDiff::Text(lines) = parse(SAMPLE) else { panic!("text diff expected") };
        assert_eq!(
            lines,
            [
                DiffLine::Hunk("@@ -1,3 +1,3 @@ fn main()".into()),
                DiffLine::Context { old: 1, new: 1, text: "one".into() },
                DiffLine::Removed { old: 2, text: "two".into() },
                DiffLine::Added { new: 2, text: "TWO".into() },
                DiffLine::Context { old: 3, new: 3, text: "three".into() },
                DiffLine::NoNewline,
            ]
        );
    }

    #[test]
    fn header_lines_are_not_content() {
        // "--- a/x" and "+++ b/x" come before the first hunk and must not count as removed/added.
        let FileDiff::Text(lines) = parse(SAMPLE) else { panic!() };
        assert!(!lines.iter().any(|l| matches!(l, DiffLine::Removed { text, .. } if text.starts_with("-- "))));
    }

    #[test]
    fn binary_and_empty() {
        assert_eq!(
            parse("diff --git a/x.png b/x.png\nindex 1..2 100644\nBinary files a/x.png and b/x.png differ\n"),
            FileDiff::Binary
        );
        assert_eq!(parse("diff --git a/a b/b\nsimilarity index 100%\nrename from a\nrename to b\n"), FileDiff::Empty);
        assert_eq!(parse_hunk_start(" -3 +3 @@"), Some((3, 3)));
    }

    #[test]
    fn the_whole_file_or_three_lines_around_changes() {
        let dir = std::env::temp_dir().join(format!("himeko-diff-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let g = |args: &[&str]| git::run(Some(&dir), args).unwrap();
        g(&["init", "-q", "-b", "main"]);
        for (k, v) in [("user.name", "T"), ("user.email", "t@example.invalid"), ("commit.gpgsign", "false")] {
            g(&["config", k, v]);
        }
        let text: Vec<String> = (1..=20).map(|n| format!("line {n}")).collect();
        std::fs::write(dir.join("a.txt"), text.join("\n") + "\n").unwrap();
        g(&["add", "a.txt"]);
        g(&["commit", "-q", "-m", "add"]);
        let mut changed = text.clone();
        changed[9] = "line ten".into();
        std::fs::write(dir.join("a.txt"), changed.join("\n") + "\n").unwrap();
        g(&["commit", "-q", "-am", "change"]);
        let repo = Repository::open(&dir).unwrap();
        let file = FileChange { kind: ChangeKind::Modified, path: "a.txt".into(), old_path: None };
        let shown =
            |whole_file| match load(&repo, Some("HEAD~1"), "HEAD", &file, Options { whole_file, ..Default::default() })
            {
                Ok(FileDiff::Text(lines)) => lines.iter().filter(|l| !matches!(l, DiffLine::Hunk(_))).count(),
                other => panic!("{other:?}"),
            };
        // Three lines each side of the change, or all 20 (the changed one as removed and added).
        assert_eq!(shown(false), 3 + 2 + 3);
        assert_eq!(shown(true), 19 + 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

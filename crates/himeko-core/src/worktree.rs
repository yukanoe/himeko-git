//! Local changes: what is staged, what is not, their diffs, and staging, unstaging and
//! committing them.

use anyhow::{Context as _, Result};

use crate::details::{ChangeKind, FileChange};
use crate::diff::{self, DiffLine, FileDiff};
use crate::git;
use crate::repo::Repository;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkingChanges {
    /// In the index, against HEAD.
    pub staged: Vec<FileChange>,
    /// In the working tree, against the index: modified, deleted, untracked and conflicted files.
    pub unstaged: Vec<FileChange>,
}

impl WorkingChanges {
    pub fn is_empty(&self) -> bool {
        self.staged.is_empty() && self.unstaged.is_empty()
    }

    /// Files with a change, counted once even when both staged and unstaged.
    pub fn file_count(&self) -> usize {
        let mut paths: Vec<&str> = self.staged.iter().chain(&self.unstaged).map(|f| f.path.as_str()).collect();
        paths.sort_unstable();
        paths.dedup();
        paths.len()
    }
}

pub fn status(repo: &Repository) -> Result<WorkingChanges> {
    let out = git::run(Some(&repo.root), ["status", "--porcelain=v1", "-z", "--untracked-files=all", "--no-renames"])?;
    Ok(parse_status(&out))
}

/// `--porcelain=v1 -z`: `XY path\0` per file (no renames: they show as a delete and an add).
fn parse_status(out: &str) -> WorkingChanges {
    let mut changes = WorkingChanges::default();
    for entry in out.split('\0').filter(|e| e.len() > 3) {
        let (x, y, path) = (entry.as_bytes()[0], entry.as_bytes()[1], entry[3..].to_owned());
        let file = |kind| FileChange { kind, path: path.clone(), old_path: None };
        if (x, y) == (b'?', b'?') {
            changes.unstaged.push(file(ChangeKind::Untracked));
            continue;
        }
        if x == b'U' || y == b'U' || (x, y) == (b'A', b'A') || (x, y) == (b'D', b'D') {
            changes.unstaged.push(file(ChangeKind::Conflicted));
            continue;
        }
        if let Some(kind) = kind_of(x) {
            changes.staged.push(file(kind));
        }
        if let Some(kind) = kind_of(y) {
            changes.unstaged.push(file(kind));
        }
    }
    changes
}

fn kind_of(code: u8) -> Option<ChangeKind> {
    Some(match code {
        b'M' => ChangeKind::Modified,
        b'A' => ChangeKind::Added,
        b'D' => ChangeKind::Deleted,
        b'R' => ChangeKind::Renamed,
        b'C' => ChangeKind::Copied,
        b'T' => ChangeKind::TypeChanged,
        _ => return None,
    })
}

/// The diff of a staged file (against HEAD) or an unstaged one (against the index). An untracked
/// file is shown whole, as added.
pub fn diff(repo: &Repository, file: &FileChange, staged: bool) -> Result<FileDiff> {
    if !staged && file.kind == ChangeKind::Untracked {
        return untracked_diff(repo, &file.path);
    }
    let mut args = vec!["diff", "--no-color", "--no-ext-diff"];
    if staged {
        args.push("--cached");
    }
    args.extend(["--", file.path.as_str()]);
    Ok(diff::parse(&git::run(Some(&repo.root), args)?))
}

/// Files larger than this are not read for display.
const MAX_SHOWN: u64 = 4 << 20;

fn untracked_diff(repo: &Repository, path: &str) -> Result<FileDiff> {
    let full = repo.root.join(path);
    let meta = std::fs::metadata(&full).with_context(|| format!("Cannot read {path}"))?;
    if meta.is_dir() {
        return Ok(FileDiff::Empty); // a nested repository
    }
    if meta.len() > MAX_SHOWN {
        return Ok(FileDiff::Binary);
    }
    let bytes = std::fs::read(&full).with_context(|| format!("Cannot read {path}"))?;
    if bytes.contains(&0) {
        return Ok(FileDiff::Binary);
    }
    let text = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<DiffLine> =
        text.lines().enumerate().map(|(i, l)| DiffLine::Added { new: i as u32 + 1, text: l.to_owned() }).collect();
    if lines.is_empty() {
        return Ok(FileDiff::Empty);
    }
    lines.insert(0, DiffLine::Hunk(format!("@@ -0,0 +1,{} @@ new file", lines.len())));
    if !text.ends_with('\n') {
        lines.push(DiffLine::NoNewline);
    }
    Ok(FileDiff::Text(lines))
}

/// Stages `paths` as they are in the working tree: changes, deletions and new files.
pub fn stage(repo: &Repository, paths: &[String]) -> Result<()> {
    let mut args = vec!["add", "--all", "--"];
    args.extend(paths.iter().map(String::as_str));
    git::run(Some(&repo.root), args)?;
    Ok(())
}

/// Takes `paths` out of the index again, leaving the working tree as it is.
pub fn unstage(repo: &Repository, paths: &[String]) -> Result<()> {
    let has_head = git::run(Some(&repo.root), ["rev-parse", "--verify", "--quiet", "HEAD"]).is_ok();
    let mut args = if has_head {
        vec!["restore", "--staged", "--"]
    } else {
        // Before the first commit there is nothing to restore from: just unstage.
        vec!["rm", "--cached", "-r", "--quiet", "--"]
    };
    args.extend(paths.iter().map(String::as_str));
    git::run(Some(&repo.root), args)?;
    Ok(())
}

/// Throws away the unstaged changes of `files` (from the unstaged list): tracked files go back
/// to their staged (or committed) content, untracked files are deleted. Staged changes stay.
pub fn discard(repo: &Repository, files: &[FileChange]) -> Result<()> {
    let (untracked, tracked): (Vec<&FileChange>, Vec<&FileChange>) =
        files.iter().filter(|f| f.kind != ChangeKind::Conflicted).partition(|f| f.kind == ChangeKind::Untracked);
    if !tracked.is_empty() {
        let mut args = vec!["restore", "--worktree", "--"];
        args.extend(tracked.iter().map(|f| f.path.as_str()));
        git::run(Some(&repo.root), args)?;
    }
    for file in untracked {
        let path = repo.root.join(&file.path);
        // A folder here is a nested repository: left alone.
        if path.is_file() || path.is_symlink() {
            std::fs::remove_file(&path).with_context(|| format!("Cannot delete {}", file.path))?;
        }
    }
    Ok(())
}

/// What to do with one hunk of a file's diff.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HunkAction {
    /// Of an unstaged diff: add the hunk to the index.
    Stage,
    /// Of a staged diff: take the hunk out of the index.
    Unstage,
    /// Of an unstaged diff: undo the hunk in the working tree.
    Discard,
}

/// Applies `action` to hunk `hunk` (0-based, in the order [`diff`] shows them) of `path`'s
/// unstaged diff (staged for [`HunkAction::Unstage`]). The diff is read again here, so a file
/// changed since it was shown fails cleanly instead of applying the wrong lines.
pub fn apply_hunk(repo: &Repository, path: &str, hunk: usize, action: HunkAction) -> Result<()> {
    let mut args = vec!["diff", "--no-color", "--no-ext-diff"];
    if action == HunkAction::Unstage {
        args.push("--cached");
    }
    args.extend(["--", path]);
    let raw = git::run_bytes(Some(&repo.root), args)?;
    let patch = hunk_patch(&raw, hunk).with_context(|| format!("{path} has changed: look at its diff again"))?;
    let args: &[&str] = match action {
        HunkAction::Stage => &["apply", "--cached", "--whitespace=nowarn", "-"],
        HunkAction::Unstage => &["apply", "--cached", "--reverse", "--whitespace=nowarn", "-"],
        HunkAction::Discard => &["apply", "--reverse", "--whitespace=nowarn", "-"],
    };
    git::run_with_input(Some(&repo.root), args, &patch)?;
    Ok(())
}

/// The file headers of a one-file diff with only its hunk `n`; `None` without such a hunk.
fn hunk_patch(raw: &[u8], n: usize) -> Option<Vec<u8>> {
    let lines: Vec<&[u8]> = raw.split_inclusive(|&b| b == b'\n').collect();
    let starts: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| l.starts_with(b"@@")).map(|(i, _)| i).collect();
    let start = *starts.get(n)?;
    let end = starts.get(n + 1).copied().unwrap_or(lines.len());
    let mut patch: Vec<u8> = lines[..starts[0]].concat();
    patch.extend(lines[start..end].concat());
    if !patch.ends_with(b"\n") {
        patch.push(b'\n');
    }
    Some(patch)
}

/// Commits what is staged; hooks run as on the command line.
pub fn commit(repo: &Repository, message: &str) -> Result<String> {
    git::run(Some(&repo.root), ["commit", "--quiet", "--cleanup=strip", "--message", message])?;
    let out = git::run(Some(&repo.root), ["log", "-1", "--format=%h %s"])?;
    Ok(format!("Committed {}", out.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_porcelain() {
        let out = "M  staged.rs\0 M unstaged.rs\0MM both.rs\0A  new.rs\0 D gone.rs\0?? untracked.txt\0UU conflict.rs\0";
        let changes = parse_status(out);
        let names = |v: &[FileChange]| v.iter().map(|f| (f.path.clone(), f.kind)).collect::<Vec<_>>();
        assert_eq!(
            names(&changes.staged),
            [
                ("staged.rs".into(), ChangeKind::Modified),
                ("both.rs".into(), ChangeKind::Modified),
                ("new.rs".into(), ChangeKind::Added)
            ]
        );
        assert_eq!(
            names(&changes.unstaged),
            [
                ("unstaged.rs".into(), ChangeKind::Modified),
                ("both.rs".into(), ChangeKind::Modified),
                ("gone.rs".into(), ChangeKind::Deleted),
                ("untracked.txt".into(), ChangeKind::Untracked),
                ("conflict.rs".into(), ChangeKind::Conflicted)
            ]
        );
        assert_eq!(changes.file_count(), 7);
    }

    #[test]
    fn stage_unstage_commit() {
        let dir = std::env::temp_dir().join(format!("himeko-worktree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let g = |args: &[&str]| git::run(Some(&dir), args).unwrap();
        g(&["init", "-q", "-b", "main"]);
        for (k, v) in [
            ("user.name", "T"),
            ("user.email", "t@example.invalid"),
            ("commit.gpgsign", "false"),
            ("core.autocrlf", "false"),
        ] {
            g(&["config", k, v]);
        }
        let repo = Repository::open(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();

        // Before the first commit.
        let changes = status(&repo).unwrap();
        assert_eq!(changes.unstaged[0].kind, ChangeKind::Untracked);
        let FileDiff::Text(lines) = diff(&repo, &changes.unstaged[0], false).unwrap() else { panic!() };
        assert_eq!(lines[1], DiffLine::Added { new: 1, text: "one".into() });
        stage(&repo, &["a.txt".into()]).unwrap();
        unstage(&repo, &["a.txt".into()]).unwrap();
        assert!(status(&repo).unwrap().staged.is_empty());
        stage(&repo, &["a.txt".into()]).unwrap();
        assert!(commit(&repo, "first\n\n# comment stripped").unwrap().starts_with("Committed "));
        assert_eq!(g(&["log", "-1", "--format=%B"]).trim(), "first");
        assert!(status(&repo).unwrap().is_empty());

        // Staged and unstaged changes of one file, and a deletion.
        std::fs::write(dir.join("a.txt"), "two\n").unwrap();
        stage(&repo, &["a.txt".into()]).unwrap();
        std::fs::write(dir.join("a.txt"), "three\n").unwrap();
        let changes = status(&repo).unwrap();
        let FileDiff::Text(staged) = diff(&repo, &changes.staged[0], true).unwrap() else { panic!() };
        assert!(staged.contains(&DiffLine::Added { new: 1, text: "two".into() }));
        let FileDiff::Text(unstaged) = diff(&repo, &changes.unstaged[0], false).unwrap() else { panic!() };
        assert!(unstaged.contains(&DiffLine::Added { new: 1, text: "three".into() }));
        unstage(&repo, &["a.txt".into()]).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "three\n"); // working tree kept
        std::fs::remove_file(dir.join("a.txt")).unwrap();
        stage(&repo, &["a.txt".into()]).unwrap();
        assert_eq!(status(&repo).unwrap().staged[0].kind, ChangeKind::Deleted);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn cuts_one_hunk() {
        let raw = b"diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1 +1 @@\n-a\n+b\n@@ -9 +9 @@\n-x\n+y\n\\ No newline at end of file\n";
        let second = hunk_patch(raw, 1).unwrap();
        assert_eq!(
            String::from_utf8(second).unwrap(),
            "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -9 +9 @@\n-x\n+y\n\\ No newline at end of file\n"
        );
        assert!(hunk_patch(raw, 2).is_none());
    }

    #[test]
    fn hunks_and_discard() {
        let dir = std::env::temp_dir().join(format!("himeko-hunks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let g = |args: &[&str]| git::run(Some(&dir), args).unwrap();
        g(&["init", "-q", "-b", "main"]);
        for (k, v) in [
            ("user.name", "T"),
            ("user.email", "t@example.invalid"),
            ("commit.gpgsign", "false"),
            ("core.autocrlf", "false"),
        ] {
            g(&["config", k, v]);
        }
        let numbered = |top: &str, bottom: &str| {
            let mut lines: Vec<String> = (1..=20).map(|i| i.to_string()).collect();
            lines[0] = top.into();
            lines[19] = bottom.into();
            lines.join("\n") + "\n"
        };
        std::fs::write(dir.join("a.txt"), numbered("1", "20")).unwrap();
        g(&["add", "."]);
        g(&["commit", "-q", "-m", "first"]);
        let repo = Repository::open(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), numbered("top", "bottom")).unwrap();

        // Two hunks: stage the second only.
        apply_hunk(&repo, "a.txt", 1, HunkAction::Stage).unwrap();
        assert_eq!(g(&["show", ":a.txt"]), numbered("1", "bottom"));
        // Unstage it again, then discard the first in the working tree.
        apply_hunk(&repo, "a.txt", 0, HunkAction::Unstage).unwrap();
        assert!(status(&repo).unwrap().staged.is_empty());
        apply_hunk(&repo, "a.txt", 0, HunkAction::Discard).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), numbered("1", "bottom"));
        assert!(apply_hunk(&repo, "a.txt", 1, HunkAction::Stage).is_err()); // only one hunk left

        // Discard whole files: a tracked change and an untracked file.
        std::fs::write(dir.join("new.txt"), "x\n").unwrap();
        let changes = status(&repo).unwrap();
        discard(&repo, &changes.unstaged).unwrap();
        assert!(status(&repo).unwrap().is_empty());
        assert!(!dir.join("new.txt").exists());
        std::fs::remove_dir_all(dir).ok();
    }
}

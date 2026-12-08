//! Merging into the current branch, and finishing or aborting a merge that stopped on conflicts.

use anyhow::{Result, bail};

use crate::git;
use crate::repo::Repository;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MergeOutcome {
    UpToDate,
    FastForward,
    /// A merge commit was created.
    Merged,
    /// git stopped with these files in conflict; the merge is in progress (see [`state`]).
    Conflicts(Vec<String>),
}

/// Merges `rev` (a branch, remote branch or commit) into the current branch. `no_ff` creates a
/// merge commit even when a fast-forward is possible. The default merge message is used.
///
/// Fails without changing anything when git refuses to start (for example local changes would be
/// overwritten); a merge stopped on conflicts is not an error but [`MergeOutcome::Conflicts`]. A
/// merge that stopped with none (its commit could not be made) is git's error, with the merge left
/// in progress to commit once the cause is fixed.
pub fn merge(repo: &Repository, rev: &str, no_ff: bool) -> Result<MergeOutcome> {
    let mut args = vec!["merge", "--no-edit", "--no-stat"];
    if no_ff {
        args.push("--no-ff");
    }
    args.push(rev);
    match git::run(Some(&repo.root), &args) {
        Ok(out) if out.contains("Already up to date") => Ok(MergeOutcome::UpToDate),
        Ok(out) if out.contains("Fast-forward") => Ok(MergeOutcome::FastForward),
        Ok(_) => Ok(MergeOutcome::Merged),
        // Stopped with files in conflict: an outcome. Stopped with none (a failing hook, a commit
        // that could not be signed) or not started: git's own error says why.
        Err(e) => match state(repo)? {
            Some(s) if !s.conflicts.is_empty() => Ok(MergeOutcome::Conflicts(s.conflicts)),
            _ => Err(e),
        },
    }
}

/// A merge stopped on conflicts (MERGE_HEAD exists).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeState {
    /// The commit being merged in.
    pub merge_head: String,
    /// First line of the prepared merge message, e.g. `Merge branch 'feature'`.
    pub title: String,
    /// Paths still unmerged.
    pub conflicts: Vec<String>,
}

/// The merge in progress, if any.
pub fn state(repo: &Repository) -> Result<Option<MergeState>> {
    let root = Some(repo.root.as_path());
    let Ok(head) = git::run(root, ["rev-parse", "-q", "--verify", "MERGE_HEAD"]) else { return Ok(None) };
    let msg_path = git::run(root, ["rev-parse", "--git-path", "MERGE_MSG"])?;
    let title = std::fs::read_to_string(repo.root.join(crate::wsl::host_path(&repo.root, msg_path.trim())))
        .ok()
        .and_then(|m| m.lines().next().map(str::to_owned))
        .unwrap_or_else(|| "Merge".to_owned());
    Ok(Some(MergeState { merge_head: head.trim().to_owned(), title, conflicts: conflicted_files(repo)? }))
}

pub(crate) fn conflicted_files(repo: &Repository) -> Result<Vec<String>> {
    let out = git::run(Some(&repo.root), ["diff", "--name-only", "-z", "--diff-filter=U"])?;
    let mut files: Vec<String> = out.split('\0').filter(|s| !s.is_empty()).map(str::to_owned).collect();
    files.dedup();
    Ok(files)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// The current branch's version.
    Ours,
    /// The merged-in version.
    Theirs,
}

/// Resolves `path` by taking one side's whole version. When that side deleted the file, the file is
/// removed.
pub fn take_side(repo: &Repository, path: &str, side: Side) -> Result<()> {
    let root = Some(repo.root.as_path());
    let flag = match side {
        Side::Ours => "--ours",
        Side::Theirs => "--theirs",
    };
    if git::run(root, ["checkout", flag, "--", path]).is_ok() {
        git::run(root, ["add", "--", path])?;
    } else {
        // That side has no version of the file: it deleted it.
        git::run(root, ["rm", "--quiet", "--", path])?;
    }
    Ok(())
}

/// Marks `path` as resolved as it is in the working tree (after editing it by hand). Refuses while
/// conflict markers are still in it.
pub fn mark_resolved(repo: &Repository, path: &str) -> Result<()> {
    let root = Some(repo.root.as_path());
    let file = repo.root.join(path);
    if file.is_file() {
        if has_conflict_markers(&std::fs::read(&file)?) {
            bail!("'{path}' still contains conflict markers");
        }
        git::run(root, ["add", "--", path])?;
    } else {
        git::run(root, ["rm", "--quiet", "--cached", "--", path])?;
    }
    Ok(())
}

/// A line opening or closing a conflict (`<<<<<<< ours`, `>>>>>>> theirs`), as git writes them.
fn has_conflict_markers(content: &[u8]) -> bool {
    content.split(|&b| b == b'\n').any(|line| {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        (line.starts_with(b"<<<<<<<") || line.starts_with(b">>>>>>>")) && line.get(7).is_none_or(|&b| b == b' ')
    })
}

/// Creates the merge commit once every conflict is resolved.
pub fn commit(repo: &Repository) -> Result<()> {
    if let Some(s) = state(repo)?
        && !s.conflicts.is_empty()
    {
        bail!("{} file(s) are still in conflict", s.conflicts.len());
    }
    // Without an editor git keeps the `# Conflicts:` comment lines of MERGE_MSG; strip them.
    git::run(Some(&repo.root), ["commit", "--no-edit", "--cleanup=strip", "--quiet"])?;
    Ok(())
}

/// Abandons the merge in progress, restoring the state from before it.
pub fn abort(repo: &Repository) -> Result<()> {
    git::run(Some(&repo.root), ["merge", "--abort"])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    /// main: base → main-change; feature: base → feature-change, both editing a.txt line 1.
    /// `ff` is a branch one commit ahead of main touching only b.txt.
    fn scratch_repo(name: &str) -> (PathBuf, Repository) {
        let dir = std::env::temp_dir().join(format!("himeko-merge-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| git::run(Some(&dir), args).unwrap();
        git(&["init", "-q", "-b", "main"]);
        for (k, v) in [
            ("user.name", "Test"),
            ("user.email", "test@example.invalid"),
            ("commit.gpgsign", "false"),
            ("core.autocrlf", "false"),
        ] {
            git(&["config", k, v]);
        }
        let write = |f: &str, s: &str| std::fs::write(dir.join(f), s).unwrap();
        write("a.txt", "base\n");
        git(&["add", "a.txt"]);
        git(&["commit", "-q", "-m", "base"]);
        git(&["switch", "-q", "-c", "feature"]);
        write("a.txt", "feature\n");
        git(&["commit", "-q", "-am", "feature change"]);
        git(&["switch", "-q", "main"]);
        git(&["switch", "-q", "-c", "ff"]);
        write("b.txt", "b\n");
        git(&["add", "b.txt"]);
        git(&["commit", "-q", "-m", "ff change"]);
        git(&["switch", "-q", "main"]);
        let repo = Repository::open(&dir).unwrap();
        (dir, repo)
    }

    fn read(dir: &Path, f: &str) -> String {
        std::fs::read_to_string(dir.join(f)).unwrap()
    }

    #[test]
    fn finds_conflict_markers() {
        assert!(has_conflict_markers(b"a\n<<<<<<< HEAD\nx\n=======\ny\n>>>>>>> feature\n"));
        assert!(has_conflict_markers(b"<<<<<<< HEAD\r\n"));
        assert!(!has_conflict_markers(b"a\n<<<<<<<<< not a marker\n// <<<<<<< inside text\n"));
    }

    #[test]
    fn fast_forward_then_up_to_date() {
        let (dir, repo) = scratch_repo("ff");
        assert_eq!(merge(&repo, "ff", false).unwrap(), MergeOutcome::FastForward);
        assert_eq!(merge(&repo, "ff", false).unwrap(), MergeOutcome::UpToDate);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn no_ff_creates_a_merge_commit() {
        let (dir, repo) = scratch_repo("noff");
        assert_eq!(merge(&repo, "ff", true).unwrap(), MergeOutcome::Merged);
        let parents = git::run(Some(&dir), ["log", "-1", "--format=%P"]).unwrap();
        assert_eq!(parents.split_whitespace().count(), 2);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn conflict_resolve_and_commit() {
        let (dir, repo) = scratch_repo("conflict");
        let git = |args: &[&str]| git::run(Some(&dir), args).unwrap();
        std::fs::write(dir.join("a.txt"), "main\n").unwrap();
        git(&["commit", "-q", "-am", "main change"]);

        assert_eq!(merge(&repo, "feature", false).unwrap(), MergeOutcome::Conflicts(vec!["a.txt".into()]));
        let s = state(&repo).unwrap().unwrap();
        assert_eq!(s.title, "Merge branch 'feature'");
        assert!(commit(&repo).is_err()); // still in conflict
        assert!(mark_resolved(&repo, "a.txt").is_err()); // markers left

        take_side(&repo, "a.txt", Side::Theirs).unwrap();
        assert_eq!(read(&dir, "a.txt"), "feature\n");
        assert_eq!(state(&repo).unwrap().unwrap().conflicts, Vec::<String>::new());
        commit(&repo).unwrap();
        assert_eq!(state(&repo).unwrap(), None);
        assert_eq!(git(&["log", "-1", "--format=%s"]).trim(), "Merge branch 'feature'");
        assert!(!git(&["log", "-1", "--format=%B"]).contains('#')); // no "# Conflicts:" comments
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn hand_edit_then_mark_resolved() {
        let (dir, repo) = scratch_repo("manual");
        let git = |args: &[&str]| git::run(Some(&dir), args).unwrap();
        std::fs::write(dir.join("a.txt"), "main\n").unwrap();
        git(&["commit", "-q", "-am", "main change"]);
        merge(&repo, "feature", false).unwrap();
        std::fs::write(dir.join("a.txt"), "both\n").unwrap();
        mark_resolved(&repo, "a.txt").unwrap();
        commit(&repo).unwrap();
        assert_eq!(read(&dir, "a.txt"), "both\n");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn abort_restores_the_branch() {
        let (dir, repo) = scratch_repo("abort");
        let git = |args: &[&str]| git::run(Some(&dir), args).unwrap();
        std::fs::write(dir.join("a.txt"), "main\n").unwrap();
        git(&["commit", "-q", "-am", "main change"]);
        let before = git(&["rev-parse", "HEAD"]);
        merge(&repo, "feature", false).unwrap();
        abort(&repo).unwrap();
        assert_eq!(state(&repo).unwrap(), None);
        assert_eq!(git(&["rev-parse", "HEAD"]), before);
        assert_eq!(read(&dir, "a.txt"), "main\n");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_merge_commit_that_cannot_be_made_is_an_error_not_conflicts() {
        let (dir, repo) = scratch_repo("unsigned");
        let git = |args: &[&str]| git::run(Some(&dir), args).unwrap();
        // Signing with a gpg that is not there, as when the app's PATH lacks it.
        git(&["config", "commit.gpgsign", "true"]);
        git(&["config", "gpg.program", "himeko-no-such-gpg"]);
        let err = merge(&repo, "ff", true).unwrap_err();
        assert!(format!("{err:#}").contains("gpg"), "{err:#}");
        // Still in progress, with nothing in conflict: committing finishes it once signing works.
        assert!(state(&repo).unwrap().unwrap().conflicts.is_empty());
        git(&["config", "commit.gpgsign", "false"]);
        commit(&repo).unwrap();
        assert_eq!(state(&repo).unwrap(), None);
        std::fs::remove_dir_all(dir).ok();
    }
}

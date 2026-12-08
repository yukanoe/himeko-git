//! Rebasing the current branch onto another commit, and continuing, skipping or aborting a rebase
//! that stopped on conflicts.

use anyhow::{Result, bail};

use crate::git;
use crate::merge;
use crate::repo::Repository;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RebaseOutcome {
    /// The branch already contains `onto`: nothing to replay.
    UpToDate,
    /// Every commit was replayed.
    Rebased,
    /// git stopped on a commit with these files in conflict; the rebase is in progress (see
    /// [`state`]).
    Conflicts(Vec<String>),
}

/// A rebase stopped part way (on conflicts, or a commit that became empty).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RebaseState {
    /// The branch being rebased, e.g. `feature`; `None` when a detached HEAD is being rebased.
    pub branch: Option<String>,
    /// The commit the branch is being replayed onto.
    pub onto: String,
    /// The commit being replayed (1-based) and how many there are; 0 when git did not record it.
    pub step: usize,
    pub total: usize,
    /// Subject of the commit being replayed.
    pub subject: String,
    /// Paths still unmerged.
    pub conflicts: Vec<String>,
}

/// What a rebase onto a commit would rewrite: the commits of the current branch that it lacks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rewrite {
    /// Commits replayed (they get new ids).
    pub replayed: usize,
    /// Of those, the ones already on a remote: after the rebase the branch and the remote diverge,
    /// and only a force push puts the new ones there.
    pub pushed: usize,
}

/// The commits a rebase of the current branch onto `onto` would rewrite, and how many of them
/// are already on a remote.
pub fn rewrite(repo: &Repository, onto: &str) -> Result<Rewrite> {
    let range = format!("{onto}..HEAD");
    let count = |extra: &[&str]| -> Result<usize> {
        let mut args = vec!["rev-list", "--count", range.as_str()];
        args.extend_from_slice(extra);
        Ok(git::run(Some(&repo.root), args)?.trim().parse().unwrap_or(0))
    };
    let replayed = count(&[])?;
    let local_only = if replayed == 0 { 0 } else { count(&["--not", "--remotes"])? };
    Ok(Rewrite { replayed, pushed: replayed - local_only.min(replayed) })
}

/// Replays the current branch's commits that `onto` lacks on top of `onto`. git refuses to start
/// (and nothing changes) with uncommitted changes; a rebase stopped on conflicts is not an error
/// but [`RebaseOutcome::Conflicts`].
pub fn rebase(repo: &Repository, onto: &str) -> Result<RebaseOutcome> {
    let before = head(repo);
    match git::run(Some(&repo.root), ["rebase", "--no-autostash", onto]) {
        Ok(out) if out.contains("is up to date") || head(repo) == before => Ok(RebaseOutcome::UpToDate),
        Ok(_) => Ok(RebaseOutcome::Rebased),
        Err(e) => stopped_or(repo, e),
    }
}

/// Goes on with the rebase once the conflicts of the current commit are resolved (and staged).
pub fn continue_rebase(repo: &Repository) -> Result<RebaseOutcome> {
    if let Some(s) = state(repo)?
        && !s.conflicts.is_empty()
    {
        bail!("{} file(s) are still in conflict", s.conflicts.len());
    }
    match git::run(Some(&repo.root), ["rebase", "--continue"]) {
        Ok(_) => Ok(RebaseOutcome::Rebased),
        Err(e) => {
            if format!("{e:#}").contains("No changes") {
                bail!("Resolving the conflicts left this commit with no changes. Skip it to go on.");
            }
            stopped_or(repo, e)
        }
    }
}

/// Leaves out the commit being replayed (its changes are dropped) and goes on with the next one.
pub fn skip(repo: &Repository) -> Result<RebaseOutcome> {
    match git::run(Some(&repo.root), ["rebase", "--skip"]) {
        Ok(_) => Ok(RebaseOutcome::Rebased),
        Err(e) => stopped_or(repo, e),
    }
}

/// Abandons the rebase: the branch goes back to where it was before it started.
pub fn abort(repo: &Repository) -> Result<()> {
    git::run(Some(&repo.root), ["rebase", "--abort"])?;
    Ok(())
}

/// After git failed: a rebase that stopped on conflicts is an outcome, anything else the error
/// (one stopped with no conflict, on a commit that could not be signed say, stays in progress).
fn stopped_or(repo: &Repository, e: anyhow::Error) -> Result<RebaseOutcome> {
    match state(repo)? {
        Some(s) if !s.conflicts.is_empty() => Ok(RebaseOutcome::Conflicts(s.conflicts)),
        _ => Err(e),
    }
}

/// The rebase in progress, if any.
pub fn state(repo: &Repository) -> Result<Option<RebaseState>> {
    // Both asked at once: one git process instead of two.
    let out = git::run(
        Some(&repo.root),
        ["rev-parse", "--path-format=absolute", "--git-path", "rebase-merge", "--git-path", "rebase-apply"],
    )?;
    // `rebase-apply` alone is also used by `git am`; a rebase writes `onto` in it.
    let Some(dir) = out
        .lines()
        .filter(|l| !l.is_empty())
        .map(|l| crate::wsl::host_path(&repo.root, l))
        .find(|path| path.join("onto").is_file())
    else {
        return Ok(None);
    };
    let read = |file: &str| std::fs::read_to_string(dir.join(file)).map(|s| s.trim().to_owned()).unwrap_or_default();
    let number = |files: &[&str]| files.iter().find_map(|f| read(f).parse::<usize>().ok()).unwrap_or(0);
    let branch = read("head-name").strip_prefix("refs/heads/").map(str::to_owned);
    let subject = read("message").lines().next().unwrap_or_default().to_owned();
    Ok(Some(RebaseState {
        branch,
        onto: read("onto"),
        step: number(&["msgnum", "next"]),
        total: number(&["end", "last"]),
        subject,
        conflicts: merge::conflicted_files(repo)?,
    }))
}

fn head(repo: &Repository) -> String {
    git::run(Some(&repo.root), ["rev-parse", "HEAD"]).map(|s| s.trim().to_owned()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge::{Side, take_side};
    use std::path::{Path, PathBuf};

    /// main: base → main change (a.txt); feature: base → feature change (a.txt) → feature more
    /// (b.txt). Checked out: feature.
    fn scratch_repo(name: &str) -> (PathBuf, Repository) {
        let dir = std::env::temp_dir().join(format!("himeko-rebase-{name}-{}", std::process::id()));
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
        write("b.txt", "b\n");
        git(&["add", "b.txt"]);
        git(&["commit", "-q", "-m", "feature more"]);
        git(&["switch", "-q", "main"]);
        let repo = Repository::open(&dir).unwrap();
        (dir, repo)
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        git::run(Some(dir), args).unwrap().trim().to_owned()
    }

    #[test]
    fn clean_rebase_and_up_to_date() {
        let (dir, repo) = scratch_repo("clean");
        std::fs::write(dir.join("c.txt"), "c\n").unwrap();
        git(&dir, &["add", "c.txt"]);
        git(&dir, &["commit", "-q", "-m", "main change"]);
        git(&dir, &["switch", "-q", "feature"]);
        assert_eq!(rebase(&repo, "main").unwrap(), RebaseOutcome::Rebased);
        assert_eq!(git(&dir, &["rev-parse", "HEAD~2"]), git(&dir, &["rev-parse", "main"]));
        assert_eq!(rebase(&repo, "main").unwrap(), RebaseOutcome::UpToDate);
        assert_eq!(state(&repo).unwrap(), None);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn conflict_resolve_continue() {
        let (dir, repo) = scratch_repo("conflict");
        std::fs::write(dir.join("a.txt"), "main\n").unwrap();
        git(&dir, &["commit", "-q", "-am", "main change"]);
        git(&dir, &["switch", "-q", "feature"]);

        assert_eq!(rebase(&repo, "main").unwrap(), RebaseOutcome::Conflicts(vec!["a.txt".into()]));
        let s = state(&repo).unwrap().unwrap();
        assert_eq!(s.branch.as_deref(), Some("feature"));
        assert_eq!(s.onto, git(&dir, &["rev-parse", "main"]));
        assert_eq!((s.step, s.total), (1, 2));
        assert_eq!(s.subject, "feature change");
        assert!(continue_rebase(&repo).is_err()); // still in conflict

        // During a rebase "theirs" is the commit being replayed.
        take_side(&repo, "a.txt", Side::Theirs).unwrap();
        assert_eq!(continue_rebase(&repo).unwrap(), RebaseOutcome::Rebased);
        assert_eq!(state(&repo).unwrap(), None);
        assert_eq!(repo.current_branch().as_deref(), Some("feature"));
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "feature\n");
        assert_eq!(git(&dir, &["log", "-1", "--format=%s"]), "feature more");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn skip_drops_the_stopped_commit() {
        let (dir, repo) = scratch_repo("skip");
        std::fs::write(
            dir.join("a.txt"),
            "main
",
        )
        .unwrap();
        git(&dir, &["commit", "-q", "-am", "main change"]);
        git(&dir, &["switch", "-q", "feature"]);
        rebase(&repo, "main").unwrap();
        assert_eq!(skip(&repo).unwrap(), RebaseOutcome::Rebased);
        assert_eq!(git(&dir, &["log", "--format=%s", "main..feature"]), "feature more");
        assert_eq!(
            std::fs::read_to_string(dir.join("a.txt")).unwrap(),
            "main
"
        );
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn abort_restores_the_branch() {
        let (dir, repo) = scratch_repo("abort");
        std::fs::write(dir.join("a.txt"), "main\n").unwrap();
        git(&dir, &["commit", "-q", "-am", "main change"]);
        git(&dir, &["switch", "-q", "feature"]);
        let before = git(&dir, &["rev-parse", "HEAD"]);
        rebase(&repo, "main").unwrap();
        abort(&repo).unwrap();
        assert_eq!(state(&repo).unwrap(), None);
        assert_eq!(git(&dir, &["rev-parse", "HEAD"]), before);
        assert_eq!(repo.current_branch().as_deref(), Some("feature"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn refuses_with_local_changes() {
        let (dir, repo) = scratch_repo("dirty");
        git(&dir, &["switch", "-q", "feature"]);
        std::fs::write(dir.join("a.txt"), "edit\n").unwrap();
        assert!(rebase(&repo, "main").is_err());
        assert_eq!(state(&repo).unwrap(), None);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn counts_pushed_commits_to_rewrite() {
        let (dir, repo) = scratch_repo("rewrite");
        git(&dir, &["switch", "-q", "feature"]);
        assert_eq!(rewrite(&repo, "main").unwrap(), Rewrite { replayed: 2, pushed: 0 });
        // The first feature commit is on a remote (as if pushed): one of the two is pushed.
        git(&dir, &["update-ref", "refs/remotes/origin/feature", "HEAD~1"]);
        assert_eq!(rewrite(&repo, "main").unwrap(), Rewrite { replayed: 2, pushed: 1 });
        assert_eq!(rewrite(&repo, "feature").unwrap(), Rewrite { replayed: 0, pushed: 0 });
        std::fs::remove_dir_all(dir).ok();
    }
}

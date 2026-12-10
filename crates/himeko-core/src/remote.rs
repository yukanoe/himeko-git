//! Talking to remotes: fetch, pull and push. Each can be cancelled. Pull and push only
//! fast-forward; when the branch and its upstream have diverged they fail with [`Diverged`], and
//! only [`pull_rebase`] and [`force_push`] (which the app offers behind its Advanced settings)
//! go further.

use anyhow::{Result, anyhow};

use crate::git::{self, Cancel};
use crate::repo::Repository;

/// The configured remotes, in git's order.
pub fn remotes(repo: &Repository) -> Result<Vec<String>> {
    Ok(git::run(Some(&repo.root), ["remote"])?.lines().filter(|l| !l.is_empty()).map(str::to_owned).collect())
}

/// The remote a new branch is pushed to: `origin` when there is one, else the first.
pub fn default_remote(repo: &Repository) -> Result<Option<String>> {
    let remotes = remotes(repo)?;
    Ok(remotes.iter().find(|r| *r == "origin").or(remotes.first()).cloned())
}

/// Where `branch` pushes and pulls: its remote and the remote's ref (`refs/heads/…`). `None`
/// without an upstream, or when the upstream is a local branch.
pub fn upstream(repo: &Repository, branch: &str) -> Option<(String, String)> {
    let get = |key: &str| {
        git::run(Some(&repo.root), ["config", "--get", &format!("branch.{branch}.{key}")])
            .ok()
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    };
    let remote = get("remote").filter(|r| r != ".")?;
    Some((remote, get("merge")?))
}

/// The current branch and its upstream each have commits the other lacks: neither a pull nor a
/// push can fast-forward. Carried as the error of [`pull`] and [`push`].
#[derive(Clone, Debug)]
pub struct Diverged {
    pub branch: String,
    /// The upstream as shown: `origin/main`.
    pub upstream: String,
    pub remote: String,
    /// The upstream's ref on the remote: `refs/heads/main`.
    pub remote_ref: String,
    /// Where the upstream was when last fetched: what a force push may replace.
    pub remote_tip: String,
    /// The upstream's commits the branch lacks, newest first: "abcd1234 subject", at most
    /// [`LISTED`].
    pub remote_only: Vec<String>,
    pub remote_only_count: usize,
    /// The branch's commits the upstream lacks.
    pub local_only_count: usize,
}

/// How many of the upstream's own commits [`Diverged`] lists.
pub const LISTED: usize = 20;

impl std::fmt::Display for Diverged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "'{}' and {} have diverged", self.branch, self.upstream)
    }
}

impl std::error::Error for Diverged {}

/// How `branch` and its upstream (as last fetched) differ.
pub fn divergence(repo: &Repository, branch: &str) -> Result<Diverged> {
    let (remote, remote_ref) = upstream(repo, branch).ok_or_else(|| anyhow!("'{branch}' has no upstream branch"))?;
    let tracking =
        git::run(Some(&repo.root), ["rev-parse", "--symbolic-full-name", &format!("{branch}@{{upstream}}")])?
            .trim()
            .to_owned();
    let remote_tip = git::run(Some(&repo.root), ["rev-parse", &tracking])?.trim().to_owned();
    let counts =
        git::run(Some(&repo.root), ["rev-list", "--left-right", "--count", &format!("{branch}...{tracking}")])?;
    let mut counts = counts.split_whitespace().map(|n| n.parse::<usize>().unwrap_or(0));
    let (local_only_count, remote_only_count) = (counts.next().unwrap_or(0), counts.next().unwrap_or(0));
    let remote_only = git::run(
        Some(&repo.root),
        ["log", "--format=%h %s", &format!("-n{LISTED}"), &format!("{branch}..{tracking}")],
    )?
    .lines()
    .map(str::to_owned)
    .collect();
    Ok(Diverged {
        branch: branch.to_owned(),
        upstream: tracking.trim_start_matches("refs/remotes/").to_owned(),
        remote,
        remote_ref,
        remote_tip,
        remote_only,
        remote_only_count,
        local_only_count,
    })
}

/// A [`pull_rebase`] that stopped at a conflict: the rebase waits to be continued or aborted.
#[derive(Debug)]
pub struct RebaseStopped;

impl std::fmt::Display for RebaseStopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The rebase stopped at a conflict: resolve it, then Continue (or Abort)")
    }
}

impl std::error::Error for RebaseStopped {}

/// `git fetch --all --prune`. Also updates the commit-graph file, which `git log --topo-order`
/// reads instead of each commit: a large history then opens about twice as fast. Git writes it
/// split, adding only the new commits.
pub fn fetch(repo: &Repository, cancel: &Cancel) -> Result<String> {
    if remotes(repo)?.is_empty() {
        return Err(anyhow!("This repository has no remote to fetch from"));
    }
    let out = git::run_cancellable(
        Some(&repo.root),
        ["-c", "fetch.writeCommitGraph=true", "fetch", "--all", "--prune"],
        cancel,
    )?;
    // Updated refs are listed as `   abc..def  main -> origin/main` (on stderr).
    let updated = out.stderr.lines().filter(|l| l.contains(" -> ")).count();
    Ok(match updated {
        0 => "Fetched: nothing new".to_owned(),
        1 => "Fetched: 1 ref updated".to_owned(),
        n => format!("Fetched: {n} refs updated"),
    })
}

/// Brings the current branch up to its upstream if that only adds commits; refuses (changing
/// nothing) when the two have diverged.
pub fn pull(repo: &Repository, cancel: &Cancel) -> Result<String> {
    let branch = repo.current_branch().ok_or_else(|| anyhow!("HEAD is detached: check out a branch to pull"))?;
    if upstream(repo, &branch).is_none() {
        return Err(anyhow!("'{branch}' has no upstream branch to pull from"));
    }
    let before = head(repo);
    let out = git::run_cancellable(
        Some(&repo.root),
        ["-c", "fetch.writeCommitGraph=true", "pull", "--ff-only", "--no-rebase"],
        cancel,
    )
    .map_err(|e| {
        let text = format!("{e:#}");
        if text.contains("Not possible to fast-forward") || text.contains("diverging branches") {
            // The pull fetched first: the upstream as git now knows it.
            match divergence(repo, &branch) {
                Ok(d) => anyhow::Error::new(d),
                Err(_) => anyhow!(
                    "'{branch}' and its upstream have diverged, so it cannot be fast-forwarded. Merge or rebase \
                     it, then pull again.\n\n{text}"
                ),
            }
        } else {
            e
        }
    })?;
    let after = head(repo);
    if before == after || out.stdout.contains("Already up to date") {
        Ok(format!("'{branch}' is already up to date"))
    } else {
        Ok(format!("Fast-forwarded '{branch}' to {}", short(&after)))
    }
}

/// Pushes `branch` to its upstream; with `set_upstream`, to that remote under the same name, and
/// makes that the upstream. Never forces: git rejects a push the remote cannot fast-forward.
pub fn push(repo: &Repository, branch: &str, set_upstream: Option<&str>, cancel: &Cancel) -> Result<String> {
    let local = format!("refs/heads/{branch}");
    let (remote, remote_ref, mut args) = match set_upstream {
        Some(remote) => (remote.to_owned(), local.clone(), vec!["push".to_owned(), "--set-upstream".to_owned()]),
        None => {
            let (remote, merge) =
                upstream(repo, branch).ok_or_else(|| anyhow!("'{branch}' has no upstream branch to push to"))?;
            (remote, merge, vec!["push".to_owned()])
        }
    };
    args.extend([remote.clone(), format!("{local}:{remote_ref}")]);
    let out = git::run_cancellable(Some(&repo.root), &args, cancel).map_err(|e| {
        let text = format!("{e:#}");
        if text.contains("[rejected]") || text.contains("non-fast-forward") || text.contains("fetch first") {
            // Fetch the upstream, to know which of its commits the branch lacks.
            let fetched = git::run_cancellable(Some(&repo.root), ["fetch", remote.as_str(), remote_ref.as_str()], cancel);
            match fetched.and_then(|_| divergence(repo, branch)) {
                Ok(d) if d.remote_only_count > 0 => anyhow::Error::new(d),
                _ => anyhow!(
                    "The remote has commits that '{branch}' does not have. Pull (or merge them) first, then push.\n\n{text}"
                ),
            }
        } else {
            e
        }
    })?;
    let target = format!("{remote}/{}", remote_ref.trim_start_matches("refs/heads/"));
    if out.stderr.contains("Everything up-to-date") {
        Ok(format!("{target} is already up to date"))
    } else {
        Ok(format!("Pushed '{branch}' to {target}"))
    }
}

/// Pushes `branch` over its upstream, replacing what is there, but only if the upstream is still
/// at `expected` (`--force-with-lease`): commits pushed by someone else since are never lost.
pub fn force_push(repo: &Repository, branch: &str, expected: &str, cancel: &Cancel) -> Result<String> {
    let (remote, remote_ref) =
        upstream(repo, branch).ok_or_else(|| anyhow!("'{branch}' has no upstream branch to push to"))?;
    let lease = format!("--force-with-lease={remote_ref}:{expected}");
    let refspec = format!("refs/heads/{branch}:{remote_ref}");
    git::run_cancellable(Some(&repo.root), ["push", lease.as_str(), remote.as_str(), refspec.as_str()], cancel).map_err(
        |e| {
            let text = format!("{e:#}");
            if text.contains("stale info") || text.contains("[rejected]") {
                anyhow!("The remote branch moved since it was fetched, so nothing was replaced. Fetch, look, and try again.\n\n{text}")
            } else {
                e
            }
        },
    )?;
    Ok(format!("Force pushed '{branch}' to {remote}/{}", remote_ref.trim_start_matches("refs/heads/")))
}

/// Pulls the current branch by rebasing its own commits onto its upstream. Fails with
/// [`RebaseStopped`] when a conflict stops the rebase partway.
pub fn pull_rebase(repo: &Repository, cancel: &Cancel) -> Result<String> {
    let branch = repo.current_branch().ok_or_else(|| anyhow!("HEAD is detached: check out a branch to pull"))?;
    if upstream(repo, &branch).is_none() {
        return Err(anyhow!("'{branch}' has no upstream branch to pull from"));
    }
    if let Err(e) = git::run_cancellable(Some(&repo.root), ["pull", "--rebase", "--no-autostash"], cancel) {
        if crate::rebase::state(repo).ok().flatten().is_some() {
            return Err(anyhow::Error::new(RebaseStopped));
        }
        return Err(e);
    }
    Ok(format!("Rebased '{branch}' onto its upstream ({})", short(&head(repo))))
}

/// Deletes `branch` on `remote` (`git push <remote> --delete <branch>`); the remote-tracking
/// branch goes with it.
pub fn delete_remote_branch(repo: &Repository, remote: &str, branch: &str, cancel: &Cancel) -> Result<String> {
    let refspec = format!(":refs/heads/{branch}");
    git::run_cancellable(Some(&repo.root), ["push", remote, refspec.as_str()], cancel)?;
    Ok(format!("Deleted {remote}/{branch}"))
}

/// Pushes tag `name` to `remote`. Never forces: a different tag of that name there is kept.
pub fn push_tag(repo: &Repository, remote: &str, name: &str, cancel: &Cancel) -> Result<String> {
    let refspec = format!("refs/tags/{name}:refs/tags/{name}");
    let out = git::run_cancellable(Some(&repo.root), ["push", remote, refspec.as_str()], cancel)?;
    if out.stderr.contains("Everything up-to-date") {
        Ok(format!("Tag {name} is already on {remote}"))
    } else {
        Ok(format!("Pushed tag {name} to {remote}"))
    }
}

/// Deletes tag `name` on `remote` (`git push <remote> :refs/tags/<name>`); the local tag stays.
pub fn delete_remote_tag(repo: &Repository, remote: &str, name: &str, cancel: &Cancel) -> Result<String> {
    let refspec = format!(":refs/tags/{name}");
    git::run_cancellable(Some(&repo.root), ["push", remote, refspec.as_str()], cancel)?;
    Ok(format!("Deleted tag {name} on {remote}"))
}

fn head(repo: &Repository) -> String {
    git::run(Some(&repo.root), ["rev-parse", "HEAD"]).map(|s| s.trim().to_owned()).unwrap_or_default()
}

fn short(id: &str) -> &str {
    &id[..id.len().min(8)]
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::*;

    /// A bare remote with one commit on main, and two clones of it.
    fn setup(name: &str) -> (PathBuf, Repository, Repository) {
        let dir = std::env::temp_dir().join(format!("himeko-remote-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let run = |cwd: &Path, args: &[&str]| git::run(Some(cwd), args).unwrap();
        run(&dir, &["init", "-q", "--bare", "-b", "main", "remote.git"]);
        let mut clones = Vec::new();
        for clone in ["a", "b"] {
            run(&dir, &["clone", "-q", "remote.git", clone]);
            let path = dir.join(clone);
            for (k, v) in [("user.name", "T"), ("user.email", "t@example.invalid"), ("commit.gpgsign", "false")] {
                run(&path, &["config", k, v]);
            }
            if clone == "a" {
                run(&path, &["commit", "-q", "--allow-empty", "-m", "first"]);
                run(&path, &["push", "-q", "origin", "main"]);
            } else {
                run(&path, &["pull", "-q", "origin", "main"]);
                run(&path, &["branch", "--set-upstream-to=origin/main"]);
            }
            clones.push(Repository::open(&path).unwrap());
        }
        let b = clones.pop().unwrap();
        (dir, clones.pop().unwrap(), b)
    }

    fn commit(repo: &Repository, message: &str) {
        git::run(Some(&repo.root), ["commit", "-q", "--allow-empty", "-m", message]).unwrap();
    }

    #[test]
    fn push_fetch_and_fast_forward() {
        let (dir, a, b) = setup("ff");
        let none = Cancel::default();
        commit(&a, "second");
        assert_eq!(push(&a, "main", None, &none).unwrap(), "Pushed 'main' to origin/main");
        assert_eq!(push(&a, "main", None, &none).unwrap(), "origin/main is already up to date");

        let info = b.root.join(".git/objects/info");
        let has_graph = || info.join("commit-graph").exists() || info.join("commit-graphs").exists();
        assert!(!has_graph());
        assert_eq!(fetch(&b, &none).unwrap(), "Fetched: 1 ref updated");
        assert!(has_graph(), "the fetch wrote no commit-graph");
        assert_eq!(fetch(&b, &none).unwrap(), "Fetched: nothing new");
        assert!(pull(&b, &none).unwrap().starts_with("Fast-forwarded 'main'"));
        assert_eq!(pull(&b, &none).unwrap(), "'main' is already up to date");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn diverged_pull_and_rejected_push_change_nothing() {
        let (dir, a, b) = setup("diverged");
        let none = Cancel::default();
        commit(&a, "from a");
        push(&a, "main", None, &none).unwrap();
        commit(&b, "from b");
        let before = head(&b);

        let err = push(&b, "main", None, &none).unwrap_err();
        let d = err.downcast_ref::<Diverged>().expect("diverged");
        assert_eq!((d.remote_only_count, d.local_only_count), (1, 1));
        assert_eq!(d.upstream, "origin/main");
        assert!(d.remote_only[0].ends_with(" from a"), "{:?}", d.remote_only);
        let err = pull(&b, &none).unwrap_err();
        assert!(err.downcast_ref::<Diverged>().is_some(), "{err:#}");
        assert_eq!(head(&b), before);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn pull_rebase_and_force_push_with_lease() {
        let (dir, a, b) = setup("force");
        let none = Cancel::default();
        commit(&a, "from a");
        push(&a, "main", None, &none).unwrap();
        commit(&b, "from b");
        // Rebase b's commit onto a's, then push normally.
        assert!(pull_rebase(&b, &none).unwrap().starts_with("Rebased 'main'"));
        push(&b, "main", None, &none).unwrap();

        // a rewrites its history; the remote moved meanwhile, so the lease (a's old view) fails.
        commit(&a, "rewritten");
        let tip = git::run(Some(&a.root), ["rev-parse", "origin/main"]).unwrap().trim().to_owned();
        let err = force_push(&a, "main", &tip, &none).unwrap_err().to_string();
        assert!(err.contains("moved since it was fetched"), "{err}");
        // After a fetch the lease holds, and b's commit is replaced.
        let d = push(&a, "main", None, &none).unwrap_err();
        let d = d.downcast_ref::<Diverged>().expect("diverged").clone();
        assert_eq!(d.remote_only_count, 1);
        force_push(&a, "main", &d.remote_tip, &none).unwrap();
        let remote = git::run(Some(&a.root), ["ls-remote", "origin", "refs/heads/main"]).unwrap();
        assert!(remote.starts_with(&head(&a)), "{remote}");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn new_branch_is_pushed_with_an_upstream() {
        let (dir, a, _) = setup("upstream");
        let none = Cancel::default();
        git::run(Some(&a.root), ["switch", "-q", "-c", "topic"]).unwrap();
        assert!(upstream(&a, "topic").is_none());
        assert!(push(&a, "topic", None, &none).is_err());
        assert_eq!(default_remote(&a).unwrap().as_deref(), Some("origin"));
        assert_eq!(push(&a, "topic", Some("origin"), &none).unwrap(), "Pushed 'topic' to origin/topic");
        assert_eq!(upstream(&a, "topic"), Some(("origin".to_owned(), "refs/heads/topic".to_owned())));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn delete_remote_branch_and_push_tag() {
        let (dir, a, b) = setup("delete");
        let none = Cancel::default();
        git::run(Some(&a.root), ["push", "-q", "origin", "main:refs/heads/topic"]).unwrap();
        fetch(&b, &none).unwrap();
        delete_remote_branch(&b, "origin", "topic", &none).unwrap();
        assert!(git::run(Some(&b.root), ["rev-parse", "--verify", "--quiet", "refs/remotes/origin/topic"]).is_err());

        git::run(Some(&b.root), ["tag", "v1"]).unwrap();
        assert_eq!(push_tag(&b, "origin", "v1", &none).unwrap(), "Pushed tag v1 to origin");
        assert_eq!(push_tag(&b, "origin", "v1", &none).unwrap(), "Tag v1 is already on origin");
        let on_remote =
            || git::run(Some(&dir.join("remote.git")), ["rev-parse", "--verify", "--quiet", "refs/tags/v1"]);
        assert!(on_remote().is_ok());
        assert_eq!(delete_remote_tag(&b, "origin", "v1", &none).unwrap(), "Deleted tag v1 on origin");
        assert!(on_remote().is_err());
        assert!(git::run(Some(&b.root), ["rev-parse", "--verify", "--quiet", "refs/tags/v1"]).is_ok());
        std::fs::remove_dir_all(dir).ok();
    }
}

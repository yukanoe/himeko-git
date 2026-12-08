//! Local branches whose upstream was deleted on the remote (`[gone]`), typically after their pull
//! request was merged: which ones are safe to delete, and deleting them.

use anyhow::Result;

use crate::git;
use crate::refs::Refs;
use crate::repo::Repository;

/// How much of a gone branch the repository's default branch already has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeState {
    /// Its commits are on the default branch.
    Merged,
    /// Its commits are not, but its changes are: squashed or rebased into it.
    SquashMerged,
    /// This many of its commits would only be in the reflog once it is deleted.
    Unmerged(usize),
}

impl MergeState {
    /// Deleting it loses nothing the default branch lacks.
    pub fn is_safe(self) -> bool {
        !matches!(self, Self::Unmerged(_))
    }
}

#[derive(Clone, Debug)]
pub struct GoneBranch {
    pub name: String,
    /// The upstream it had, e.g. `origin/feature/x`.
    pub upstream: String,
    pub state: MergeState,
}

/// The gone branches other than the checked-out ones (here or in another working tree), and how merged each is into the default
/// branch: its remote copy (`origin/main`, what the pull requests went into) when there is one,
/// else the local one, else HEAD.
pub fn list(repo: &Repository, refs: &Refs) -> Result<Vec<GoneBranch>> {
    let base = base_ref(refs);
    let root = Some(repo.root.as_path());
    let base_tree = git::run(root, ["rev-parse", &format!("{base}^{{tree}}")])?.trim().to_owned();
    let gone: Vec<_> = refs.branches.iter().filter(|b| b.upstream_gone && !b.checked_out()).collect();
    // Up to three git processes a branch, about 40 ms each on Windows: a few branches at a time.
    let mut listed = Vec::with_capacity(gone.len());
    for group in gone.chunks(8) {
        std::thread::scope(|s| {
            let states: Vec<_> = group
                .iter()
                .map(|b| s.spawn(|| merge_state(repo, &base, &base_tree, &format!("refs/heads/{}", b.name))))
                .collect();
            for (b, state) in group.iter().zip(states) {
                listed.push(GoneBranch {
                    name: b.name.clone(),
                    upstream: b.upstream.clone().unwrap_or_default(),
                    state: state.join().unwrap_or(MergeState::Unmerged(0)),
                });
            }
        });
    }
    Ok(listed)
}

/// The ref gone branches are compared with.
fn base_ref(refs: &Refs) -> String {
    let Some(default) = refs.default_branch.as_deref() else { return "HEAD".into() };
    let remote = ["origin"]
        .into_iter()
        .chain(refs.remotes.keys().map(String::as_str))
        .find_map(|r| refs.remotes.get(r)?.iter().find(|rb| rb.branch == default));
    match remote {
        Some(rb) => format!("refs/remotes/{}", rb.name),
        None if refs.branches.iter().any(|b| b.name == default) => format!("refs/heads/{default}"),
        None => "HEAD".into(),
    }
}

fn merge_state(repo: &Repository, base: &str, base_tree: &str, branch: &str) -> MergeState {
    let root = Some(repo.root.as_path());
    if git::run(root, ["merge-base", "--is-ancestor", branch, base]).is_ok() {
        return MergeState::Merged;
    }
    // Merging it into the base changes nothing: its changes are there already (squashed). The
    // merge is only computed (git 2.38+), the working tree and refs are not touched.
    let merged_tree = git::run(root, ["merge-tree", "--write-tree", base, branch]);
    if merged_tree.is_ok_and(|out| out.lines().next().map(str::trim) == Some(base_tree)) {
        return MergeState::SquashMerged;
    }
    let count = git::run(root, ["rev-list", "--count", &format!("{base}..{branch}")])
        .ok()
        .and_then(|out| out.trim().parse().ok())
        .unwrap_or(0);
    MergeState::Unmerged(count)
}

/// Deletes the local branches `names` (force: git would refuse the squash-merged and unmerged
/// ones). Goes on past a failure and reports what was and was not deleted.
pub fn delete(repo: &Repository, names: &[String]) -> Result<String> {
    let root = Some(repo.root.as_path());
    let mut failed = Vec::new();
    for name in names {
        if let Err(e) = git::run(root, ["branch", "-D", name]) {
            failed.push(format!("{name}: {e:#}"));
        }
    }
    let deleted = names.len() - failed.len();
    let summary = format!("Deleted {deleted} branch{}", if deleted == 1 { "" } else { "es" });
    if failed.is_empty() { Ok(summary) } else { anyhow::bail!("{summary}; could not delete:\n{}", failed.join("\n")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merged_squashed_and_unmerged() {
        let dir = std::env::temp_dir().join(format!("himeko-gone-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (remote, local) = (dir.join("remote.git"), dir.join("local"));
        std::fs::create_dir_all(&local).unwrap();
        let g = |at: &std::path::Path, args: &[&str]| git::run(Some(at), args).unwrap();
        g(&dir, &["init", "-q", "--bare", "-b", "main", remote.to_str().unwrap()]);
        g(&local, &["init", "-q", "-b", "main"]);
        for (k, v) in [("user.name", "T"), ("user.email", "t@example.invalid"), ("commit.gpgsign", "false")] {
            g(&local, &["config", k, v]);
        }
        let commit = |file: &str, text: &str| {
            std::fs::write(local.join(file), text).unwrap();
            g(&local, &["add", file]);
            g(&local, &["commit", "-q", "-m", file]);
        };
        commit("a.txt", "a\n");
        g(&local, &["remote", "add", "origin", remote.to_str().unwrap()]);
        g(&local, &["push", "-q", "-u", "origin", "main"]);
        // Four branches pushed with upstreams, each with one commit.
        for name in ["merged", "squashed", "open", "elsewhere"] {
            g(&local, &["checkout", "-q", "-b", name, "main"]);
            commit(&format!("{name}.txt"), "x\ny\n");
            g(&local, &["push", "-q", "-u", "origin", name]);
        }
        g(&local, &["checkout", "-q", "main"]);
        // `merged` merged as is, `squashed` as a new commit with the same change; `open` not.
        g(&local, &["merge", "-q", "--ff-only", "merged"]);
        // `elsewhere` is checked out in another working tree: not listed, git would not delete it.
        let other = dir.join("elsewhere");
        g(&local, &["worktree", "add", "-q", other.to_str().unwrap(), "elsewhere"]);
        g(&local, &["merge", "-q", "--squash", "squashed"]);
        g(&local, &["commit", "-q", "-m", "squash"]);
        g(&local, &["push", "-q", "origin", "main"]);
        for name in ["merged", "squashed", "open", "elsewhere"] {
            g(&local, &["push", "-q", "origin", "--delete", name]);
        }
        g(&local, &["fetch", "-q", "--prune"]);

        let repo = Repository::open(&local).unwrap();
        let refs = crate::refs::load(&repo).unwrap();
        let mut gone = list(&repo, &refs).unwrap();
        gone.sort_by(|a, b| a.name.cmp(&b.name));
        let states: Vec<_> = gone.iter().map(|b| (b.name.as_str(), b.state)).collect();
        assert_eq!(
            states,
            [("merged", MergeState::Merged), ("open", MergeState::Unmerged(1)), ("squashed", MergeState::SquashMerged)]
        );
        assert_eq!(gone[0].upstream, "origin/merged");

        delete(&repo, &["merged".into(), "squashed".into()]).unwrap();
        let left: Vec<_> = crate::refs::load(&repo).unwrap().branches.into_iter().map(|b| b.name).collect();
        assert_eq!(left, ["elsewhere", "main", "open"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

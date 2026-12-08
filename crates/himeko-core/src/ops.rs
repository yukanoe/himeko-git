//! Operations that change the repository: checkout, branches, tags and reset.

use anyhow::Result;

use crate::git;
use crate::repo::Repository;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckoutTarget {
    /// A local branch, by its short name.
    Branch(String),
    /// A remote-tracking branch such as `origin/feature/x`: switches to the local branch of the
    /// same name, creating it to track the remote one when it does not exist.
    Remote(String),
    /// A commit, leaving HEAD detached.
    Detached(String),
}

/// Checks out `target`; returns a one-line summary for the user. git refuses (and nothing changes)
/// when local changes would be overwritten.
pub fn checkout(repo: &Repository, target: &CheckoutTarget) -> Result<String> {
    let root = Some(repo.root.as_path());
    match target {
        CheckoutTarget::Branch(name) => {
            git::run(root, ["switch", "--no-guess", name.as_str()])?;
            Ok(format!("Switched to {name}"))
        }
        CheckoutTarget::Remote(remote_branch) => {
            let remotes = git::run(root, ["remote"])?;
            let local = local_name_for_remote(remote_branch, remotes.lines()).unwrap_or(remote_branch.as_str());
            if git::run(root, ["show-ref", "--verify", "--quiet", &format!("refs/heads/{local}")]).is_ok() {
                git::run(root, ["switch", "--no-guess", local])?;
                Ok(format!("Switched to the existing local branch {local}"))
            } else {
                git::run(root, ["switch", "--no-guess", "--track", remote_branch.as_str()])?;
                Ok(format!("Created {local} tracking {remote_branch} and switched to it"))
            }
        }
        CheckoutTarget::Detached(id) => {
            git::run(root, ["switch", "--detach", id.as_str()])?;
            Ok(format!("HEAD is now detached at {}", &id[..id.len().min(8)]))
        }
    }
}

/// `origin/feature/x` → `feature/x`, matching the longest remote name (a remote may contain `/`).
fn local_name_for_remote<'a, 'r>(remote_branch: &'a str, remotes: impl Iterator<Item = &'r str>) -> Option<&'a str> {
    remotes
        .filter(|r| !r.is_empty())
        .filter_map(|r| remote_branch.strip_prefix(r)?.strip_prefix('/').map(|rest| (r.len(), rest)))
        .max_by_key(|(len, _)| *len)
        .map(|(_, rest)| rest)
}

/// Creates branch `name` at `start` (a commit or ref), and switches to it when `switch`. git
/// refuses a name that is taken or not valid, and (with `switch`) local changes that would be
/// overwritten; nothing changes then.
pub fn create_branch(repo: &Repository, name: &str, start: &str, switch: bool) -> Result<String> {
    let root = Some(repo.root.as_path());
    if switch {
        git::run(root, ["switch", "--no-track", "-c", name, start])?;
        Ok(format!("Created {name} and switched to it"))
    } else {
        git::run(root, ["branch", "--no-track", name, start])?;
        Ok(format!("Created {name} at {}", &start[..start.len().min(8)]))
    }
}

/// Renames local branch `old` to `new`. git refuses a taken or invalid name; nothing changes then.
pub fn rename_branch(repo: &Repository, old: &str, new: &str) -> Result<String> {
    git::run(Some(&repo.root), ["branch", "--move", old, new])?;
    Ok(format!("Renamed {old} to {new}"))
}

/// Why deleting a branch failed, when the user can do something about it.
pub const NOT_MERGED: &str = "not fully merged";

/// Deletes local branch `name`. Without `force` git refuses a branch whose commits no other branch
/// (or its upstream) contains; the error then contains [`NOT_MERGED`].
pub fn delete_branch(repo: &Repository, name: &str, force: bool) -> Result<String> {
    git::run(Some(&repo.root), ["branch", if force { "-D" } else { "-d" }, name])?;
    Ok(format!("Deleted branch {name}"))
}

/// Creates tag `name` at `target`: annotated with `message` when it is not empty, else lightweight.
pub fn create_tag(repo: &Repository, name: &str, target: &str, message: &str) -> Result<String> {
    let root = Some(repo.root.as_path());
    let message = message.trim();
    if message.is_empty() {
        git::run(root, ["tag", name, target])?;
    } else {
        git::run(root, ["tag", "--annotate", "--message", message, name, target])?;
    }
    Ok(format!("Created tag {name} at {}", &target[..target.len().min(8)]))
}

/// Deletes local tag `name` (a copy pushed to a remote stays there).
pub fn delete_tag(repo: &Repository, name: &str) -> Result<String> {
    git::run(Some(&repo.root), ["tag", "--delete", name])?;
    Ok(format!("Deleted tag {name}"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResetMode {
    /// Keep the changes of the commits left behind, staged.
    Soft,
    /// Keep them in the working tree, unstaged.
    Mixed,
    /// Discard them and every uncommitted change to tracked files.
    Hard,
}

impl ResetMode {
    fn flag(self) -> &'static str {
        match self {
            ResetMode::Soft => "--soft",
            ResetMode::Mixed => "--mixed",
            ResetMode::Hard => "--hard",
        }
    }
}

/// Moves the current branch (or the detached HEAD) to `id`. The old position stays in the reflog.
pub fn reset(repo: &Repository, id: &str, mode: ResetMode) -> Result<String> {
    git::run(Some(&repo.root), ["reset", "--quiet", mode.flag(), id])?;
    Ok(format!("Reset ({}) to {}", &mode.flag()[2..], &id[..id.len().min(8)]))
}

/// Whether tracked files have staged or unstaged changes (untracked files do not count: a hard
/// reset leaves them alone).
pub fn has_local_changes(repo: &Repository) -> Result<bool> {
    Ok(!git::run(Some(&repo.root), ["status", "--porcelain", "--untracked-files=no"])?.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn local_name_strips_the_longest_remote() {
        let remotes = ["origin", "team", "team/sub"];
        assert_eq!(local_name_for_remote("origin/feature/x", remotes.into_iter()), Some("feature/x"));
        assert_eq!(local_name_for_remote("team/sub/main", remotes.into_iter()), Some("main"));
        assert_eq!(local_name_for_remote("other/main", remotes.into_iter()), None);
    }

    /// A throwaway repository with two commits on main and a `feature` branch at the first one.
    fn scratch_repo(name: &str) -> (std::path::PathBuf, Repository) {
        let dir = std::env::temp_dir().join(format!("himeko-ops-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| git::run(Some(&dir), args).unwrap();
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "Test"]);
        git(&["config", "user.email", "test@example.invalid"]);
        git(&["config", "commit.gpgsign", "false"]);
        git(&["config", "core.autocrlf", "false"]); // file contents are compared byte for byte
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        git(&["add", "a.txt"]);
        git(&["commit", "-q", "-m", "first"]);
        git(&["branch", "feature"]);
        std::fs::write(dir.join("a.txt"), "two\n").unwrap();
        git(&["commit", "-q", "-am", "second"]);
        let repo = Repository::open(&dir).unwrap();
        (dir, repo)
    }

    fn head(dir: &Path) -> String {
        git::run(Some(dir), ["rev-parse", "HEAD"]).unwrap().trim().to_owned()
    }

    #[test]
    fn checkout_branch_and_detached() {
        let (dir, repo) = scratch_repo("checkout");
        checkout(&repo, &CheckoutTarget::Branch("feature".into())).unwrap();
        assert_eq!(repo.current_branch().as_deref(), Some("feature"));
        let first = head(&dir);
        checkout(&repo, &CheckoutTarget::Branch("main".into())).unwrap();
        checkout(&repo, &CheckoutTarget::Detached(first.clone())).unwrap();
        assert_eq!(repo.current_branch(), None);
        assert_eq!(head(&dir), first);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn checkout_refuses_to_overwrite_local_changes() {
        let (dir, repo) = scratch_repo("dirty");
        std::fs::write(dir.join("a.txt"), "local edit\n").unwrap();
        assert!(checkout(&repo, &CheckoutTarget::Branch("feature".into())).is_err());
        assert_eq!(repo.current_branch().as_deref(), Some("main"));
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "local edit\n");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn create_branch_with_and_without_switching() {
        let (dir, repo) = scratch_repo("branch");
        let first = git::run(Some(&dir), ["rev-parse", "feature"]).unwrap().trim().to_owned();
        create_branch(&repo, "topic/a", &first, false).unwrap();
        assert_eq!(repo.current_branch().as_deref(), Some("main"));
        assert_eq!(git::run(Some(&dir), ["rev-parse", "topic/a"]).unwrap().trim(), first);

        create_branch(&repo, "topic/b", "HEAD", true).unwrap();
        assert_eq!(repo.current_branch().as_deref(), Some("topic/b"));

        assert!(create_branch(&repo, "topic/a", "HEAD", false).is_err()); // taken
        assert!(create_branch(&repo, "bad name", "HEAD", false).is_err());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn reset_modes() {
        let (dir, repo) = scratch_repo("reset");
        let first = git::run(Some(&dir), ["rev-parse", "feature"]).unwrap().trim().to_owned();

        reset(&repo, &first, ResetMode::Soft).unwrap();
        assert_eq!(head(&dir), first);
        assert!(has_local_changes(&repo).unwrap()); // "two" is staged
        let staged = git::run(Some(&dir), ["diff", "--cached", "--name-only"]).unwrap();
        assert_eq!(staged.trim(), "a.txt");

        reset(&repo, &first, ResetMode::Hard).unwrap();
        assert!(!has_local_changes(&repo).unwrap());
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "one\n");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn rename_and_delete_branches() {
        let (dir, repo) = scratch_repo("rename");
        rename_branch(&repo, "feature", "topic").unwrap();
        assert!(git::run(Some(&dir), ["rev-parse", "--verify", "--quiet", "refs/heads/feature"]).is_err());
        // `topic` is behind main: merged, so a plain delete works.
        delete_branch(&repo, "topic", false).unwrap();

        create_branch(&repo, "side", "HEAD", true).unwrap();
        std::fs::write(
            dir.join("a.txt"),
            "side
",
        )
        .unwrap();
        git::run(Some(&dir), ["commit", "-q", "-am", "side"]).unwrap();
        checkout(&repo, &CheckoutTarget::Branch("main".into())).unwrap();
        let err = delete_branch(&repo, "side", false).unwrap_err();
        assert!(format!("{err:#}").contains(NOT_MERGED));
        delete_branch(&repo, "side", true).unwrap();
        assert!(delete_branch(&repo, "main", true).is_err()); // checked out
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn create_and_delete_tags() {
        let (dir, repo) = scratch_repo("tags");
        let head = head(&dir);
        create_tag(&repo, "v1", &head, "").unwrap();
        create_tag(&repo, "v2", "feature", "Release two").unwrap();
        let kind = |t: &str| git::run(Some(&dir), ["cat-file", "-t", t]).unwrap().trim().to_owned();
        assert_eq!(kind("v1"), "commit");
        assert_eq!(kind("v2"), "tag");
        assert!(create_tag(&repo, "v1", &head, "").is_err()); // taken
        delete_tag(&repo, "v1").unwrap();
        assert!(git::run(Some(&dir), ["rev-parse", "--verify", "--quiet", "refs/tags/v1"]).is_err());
        std::fs::remove_dir_all(dir).ok();
    }
}

//! The repository's other working trees (`git worktree`), made outside the app (a terminal, a
//! coding tool): to list them, open one as a repository, and delete one once its work is done.
//! Making them is left to the command line.

use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::git;
use crate::repo::Repository;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Worktree {
    /// Its folder, as this program opens it.
    pub path: PathBuf,
    /// Its folder as git printed it, which git commands take (a Linux path in WSL).
    git_path: String,
    /// The checked-out branch; `None` when HEAD is detached.
    pub branch: Option<String>,
    /// Locked (`git worktree lock`), so that it is not deleted: it is left alone here.
    pub locked: bool,
    /// Its folder is gone: deleting it only drops what git keeps about it.
    pub missing: bool,
}

impl Worktree {
    /// The folder name, shown as its name.
    pub fn name(&self) -> String {
        crate::repo::folder_name(&self.path)
    }
}

/// The working trees of the repository other than `repo` itself (and a bare main repository).
pub fn list(repo: &Repository) -> Result<Vec<Worktree>> {
    // A main working tree with no `.git/worktrees` has none: no git process for it.
    let git_dir = repo.root.join(".git");
    if git_dir.is_dir() && !git_dir.join("worktrees").is_dir() {
        return Ok(Vec::new());
    }
    let out = git::run(Some(&repo.root), ["worktree", "list", "--porcelain", "-z"])?;
    Ok(parse(&out, &repo.root).into_iter().filter(|w| !crate::repo::same_path(&w.path, &repo.root)).collect())
}

/// Records of `worktree <path>`, `HEAD <id>`, `branch <ref>` or `detached`, and the flags `bare`,
/// `locked [reason]` and `prunable [reason]`; each field ends with NUL, each record with one more.
fn parse(out: &str, root: &Path) -> Vec<Worktree> {
    out.split("\0\0")
        .filter_map(|record| {
            let fields: Vec<&str> = record.split('\0').filter(|f| !f.is_empty()).collect();
            let printed = fields.iter().find_map(|f| f.strip_prefix("worktree "))?;
            let has = |flag: &str| fields.iter().any(|f| *f == flag || f.starts_with(&format!("{flag} ")));
            if has("bare") {
                return None;
            }
            Some(Worktree {
                path: crate::repo::native_path(crate::wsl::host_path(root, printed)),
                git_path: printed.to_owned(),
                branch: fields.iter().find_map(|f| f.strip_prefix("branch refs/heads/")).map(str::to_owned),
                locked: has("locked"),
                missing: has("prunable"),
            })
        })
        .collect()
}

/// Why deleting a working tree failed when it has changes, which `force` would throw away.
pub const HAS_CHANGES: &str = "contains modified or untracked files";

/// Deletes the working tree `worktree`: its folder and what git keeps about it. Its branch stays.
/// Without `force` git refuses one with local changes; the error then contains [`HAS_CHANGES`].
pub fn remove(repo: &Repository, worktree: &Worktree, force: bool) -> Result<String> {
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.push(&worktree.git_path);
    git::run(Some(&repo.root), args)?;
    Ok(format!("Deleted the worktree {}", worktree.name()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_list() {
        let out = "worktree /r\0HEAD 1111\0branch refs/heads/main\0\0worktree /w/a\0HEAD 2222\0branch refs/heads/feature/x\0\0worktree /w/b\0HEAD 3333\0detached\0locked usb\0\0worktree /w/c\0HEAD 4444\0branch refs/heads/c\0prunable gitdir file points to non-existent location\0\0";
        let list = parse(out, Path::new("/r"));
        let shown: Vec<_> =
            list.iter().map(|w| (w.git_path.as_str(), w.branch.as_deref(), w.locked, w.missing)).collect();
        assert_eq!(
            shown,
            [
                ("/r", Some("main"), false, false),
                ("/w/a", Some("feature/x"), false, false),
                ("/w/b", None, true, false),
                ("/w/c", Some("c"), false, true),
            ]
        );
        assert!(parse("worktree /bare\0bare\0\0", Path::new("/bare")).is_empty());
    }

    #[test]
    fn lists_and_removes() {
        let dir = std::env::temp_dir().join(format!("himeko-worktrees-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let main = dir.join("main");
        std::fs::create_dir_all(&main).unwrap();
        let g = |args: &[&str]| git::run(Some(&main), args).unwrap();
        g(&["init", "-q", "-b", "main"]);
        g(&["-c", "user.name=T", "-c", "user.email=t@example.invalid", "commit", "-q", "--allow-empty", "-m", "one"]);
        let repo = Repository::open(&main).unwrap();
        assert!(list(&repo).unwrap().is_empty());

        let (clean, dirty) = (dir.join("clean"), dir.join("dirty"));
        g(&["worktree", "add", "-q", "-b", "clean", clean.to_str().unwrap()]);
        g(&["worktree", "add", "-q", "--detach", dirty.to_str().unwrap()]);
        std::fs::write(dirty.join("new.txt"), "x").unwrap();
        let listed = list(&repo).unwrap();
        assert_eq!(
            listed.iter().map(|w| (w.name(), w.branch.clone())).collect::<Vec<_>>(),
            [("clean".to_owned(), Some("clean".to_owned())), ("dirty".to_owned(), None)]
        );
        // From inside a linked one, the main one is listed and not itself.
        let inside = Repository::open(&clean).unwrap();
        assert_eq!(list(&inside).unwrap().iter().map(Worktree::name).collect::<Vec<_>>(), ["main", "dirty"]);

        remove(&repo, &listed[0], false).unwrap();
        assert!(!clean.exists());
        let err = format!("{:#}", remove(&repo, &listed[1], false).unwrap_err());
        assert!(err.contains(HAS_CHANGES), "{err}");
        remove(&repo, &listed[1], true).unwrap();
        assert!(list(&repo).unwrap().is_empty());
        // The branch stays.
        assert!(g(&["branch", "--list", "clean"]).contains("clean"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

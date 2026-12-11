//! Stashes: saving local changes aside, listing them, and applying, popping or dropping one.

use anyhow::{Context as _, Result};

use crate::details::{ChangeKind, CommitDetails, FileChange};
use crate::git;
use crate::repo::Repository;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stash {
    /// Position in the stash list: `stash@{index}`.
    pub index: usize,
    pub id: String,
    /// The commit the changes were made on.
    pub base: String,
    /// git's description, e.g. `On main: message` or `WIP on main: abc123 subject`.
    pub message: String,
}

impl Stash {
    pub fn name(&self) -> String {
        format!("stash@{{{}}}", self.index)
    }
}

/// Newest first, as git numbers them.
pub fn list(repo: &Repository) -> Result<Vec<Stash>> {
    let out = git::run(Some(&repo.root), ["stash", "list", "--format=%H%x1f%P%x1f%gs"])?;
    Ok(out
        .lines()
        .enumerate()
        .filter_map(|(index, line)| {
            let mut f = line.splitn(3, '\u{1f}');
            let id = f.next()?.to_owned();
            let base = f.next()?.split_whitespace().next()?.to_owned();
            let message = f.next()?.to_owned();
            Some(Stash { index, id, base, message })
        })
        .collect())
}

/// Saves the local changes (and untracked files with `untracked`) as a new stash and cleans the
/// working tree. `None` when there was nothing to save.
pub fn save(repo: &Repository, message: &str, untracked: bool) -> Result<Option<String>> {
    let mut args = vec!["stash", "push"];
    if untracked {
        args.push("--include-untracked");
    }
    if !message.trim().is_empty() {
        args.extend(["--message", message.trim()]);
    }
    let out = git::run(Some(&repo.root), args)?;
    if out.contains("No local changes to save") {
        return Ok(None);
    }
    Ok(Some(match message.trim() {
        "" => "Stashed the local changes".to_owned(),
        m => format!("Stashed the local changes: {m}"),
    }))
}

/// Applies `stash@{index}` to the working tree; `pop` also drops it, unless applying stopped on
/// conflicts (then git keeps it).
pub fn apply(repo: &Repository, index: usize, pop: bool) -> Result<String> {
    let name = format!("stash@{{{index}}}");
    git::run(Some(&repo.root), ["stash", if pop { "pop" } else { "apply" }, name.as_str()])
        .with_context(|| format!("Could not apply {name}; the stash is kept"))?;
    Ok(if pop { format!("Applied and dropped {name}") } else { format!("Applied {name}") })
}

/// What `stash` holds, as a commit's details: its message, the tracked files it changes against
/// the commit it was made on (staged and unstaged together, as applying it puts them back), then
/// the untracked files it took, if any.
pub fn details(repo: &Repository, stash: &Stash) -> Result<CommitDetails> {
    let mut d = crate::details::load(repo, &stash.id)?;
    // Its second parent holds the index and its third the untracked files: shown as files, not
    // as parents.
    let untracked = d.parents.get(2).cloned();
    d.parents.truncate(1);
    if let Some(untracked) = &untracked {
        let out = git::run(Some(&repo.root), ["ls-tree", "-r", "-z", "--name-only", untracked.as_str()])?;
        d.files.extend(out.split('\0').filter(|p| !p.is_empty()).map(|p| FileChange {
            kind: ChangeKind::Untracked,
            path: p.to_owned(),
            old_path: None,
        }));
    }
    d.untracked_commit = untracked;
    Ok(d)
}

/// Deletes `stash@{index}` (it can still be found with `git fsck` for a while).
pub fn drop(repo: &Repository, index: usize) -> Result<String> {
    let name = format!("stash@{{{index}}}");
    git::run(Some(&repo.root), ["stash", "drop", name.as_str()])?;
    Ok(format!("Dropped {name}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_list_apply_pop_drop() {
        let dir = std::env::temp_dir().join(format!("himeko-stash-{}", std::process::id()));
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
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        g(&["add", "a.txt"]);
        g(&["commit", "-q", "-m", "first"]);
        let repo = Repository::open(&dir).unwrap();
        let head = g(&["rev-parse", "HEAD"]).trim().to_owned();

        assert_eq!(save(&repo, "", false).unwrap(), None); // nothing to save
        std::fs::write(dir.join("a.txt"), "two\n").unwrap();
        std::fs::write(dir.join("new.txt"), "untracked\n").unwrap();
        assert!(save(&repo, "first try", false).unwrap().is_some());
        assert!(dir.join("new.txt").exists()); // untracked left alone
        std::fs::write(dir.join("a.txt"), "three\n").unwrap();
        assert!(save(&repo, "", true).unwrap().is_some());
        assert!(!dir.join("new.txt").exists());

        let stashes = list(&repo).unwrap();
        assert_eq!(stashes.len(), 2);

        // The newest took a.txt's change and the untracked new.txt; the older only a.txt.
        let d = details(&repo, &stashes[0]).unwrap();
        assert_eq!(d.parents, std::slice::from_ref(&head));
        let files: Vec<_> = d.files.iter().map(|f| (f.kind, f.path.as_str())).collect();
        assert_eq!(files, [(ChangeKind::Modified, "a.txt"), (ChangeKind::Untracked, "new.txt")]);
        let shown = |file: &FileChange| match crate::diff::of(&repo, &d, file, Default::default()).unwrap() {
            crate::diff::FileDiff::Text(lines) => format!("{lines:?}"),
            other => format!("{other:?}"),
        };
        assert!(shown(&d.files[0]).contains("three"));
        assert!(shown(&d.files[1]).contains("untracked"));
        let older = details(&repo, &stashes[1]).unwrap();
        assert!(older.untracked_commit.is_none());
        assert_eq!(older.files.len(), 1);
        assert_eq!(stashes[1].message, "On main: first try");
        assert_eq!((stashes[0].index, stashes[0].base.as_str()), (0, head.as_str()));

        apply(&repo, 1, false).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "two\n");
        assert_eq!(list(&repo).unwrap().len(), 2);
        g(&["checkout", "--", "a.txt"]);
        apply(&repo, 0, true).unwrap();
        assert!(dir.join("new.txt").exists());
        assert_eq!(list(&repo).unwrap().len(), 1);
        drop(&repo, 0).unwrap();
        assert!(list(&repo).unwrap().is_empty());
        std::fs::remove_dir_all(dir).ok();
    }
}

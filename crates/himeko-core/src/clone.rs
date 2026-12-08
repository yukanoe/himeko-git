//! Cloning a repository into a new folder.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use crate::git::{self, Cancel};

/// The folder a clone of `url` gets by default, as git names it: the last part of the URL's path
/// without `.git` (`git@github.com:org/app.git` → `app`). Empty when the URL has none.
pub fn folder_name(url: &str) -> String {
    let path = url.trim().trim_end_matches(['/', '\\']);
    let path = path.strip_suffix(".git").unwrap_or(path).trim_end_matches(['/', '\\']);
    let last = path.rsplit(['/', '\\', ':']).next().unwrap_or("");
    last.trim().to_owned()
}

/// Why `name` in `parent` cannot take a clone, if it cannot.
pub fn check_target(parent: &Path, name: &str) -> Option<String> {
    if name.is_empty() {
        return Some("Enter a folder name".into());
    }
    if name.contains(['/', '\\']) || name == "." || name == ".." {
        return Some("The folder name cannot contain a path".into());
    }
    if !parent.is_dir() {
        return Some(format!("{} is not a folder", parent.display()));
    }
    let target = parent.join(name);
    let empty = |p: &Path| std::fs::read_dir(p).is_ok_and(|mut entries| entries.next().is_none());
    if target.exists() && !(target.is_dir() && empty(&target)) {
        return Some(format!("{} already exists", target.display()));
    }
    None
}

/// Clones `url` into `parent/name` and returns that folder. A clone that fails or is cancelled
/// leaves nothing behind when the folder did not exist before (git killed midway would).
pub fn clone(url: &str, parent: &Path, name: &str, cancel: &Cancel) -> Result<PathBuf> {
    if let Some(problem) = check_target(parent, name) {
        bail!(problem);
    }
    let target = parent.join(name);
    let existed = target.exists();
    let result = git::run_cancellable(Some(parent), ["clone", "--progress", "--", url.trim(), name], cancel);
    if let Err(e) = result {
        if !existed && target.exists() {
            let _ = std::fs::remove_dir_all(&target);
        }
        return Err(e);
    }
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_names() {
        assert_eq!(folder_name("https://github.com/acme/web-shop.git"), "web-shop");
        assert_eq!(folder_name("git@github.com:org/app.git"), "app");
        assert_eq!(folder_name("git@host:app.git"), "app");
        assert_eq!(folder_name("https://example.com/repo/"), "repo");
        assert_eq!(folder_name("/srv/git/project.git/"), "project");
        assert_eq!(folder_name(""), "");
    }

    #[test]
    fn clones_and_refuses_a_used_folder() {
        let dir = std::env::temp_dir().join(format!("himeko-clone-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let src = dir.join("src");
        let g = |args: &[&str]| git::run(Some(&src), args).unwrap();
        g(&["init", "-q", "-b", "main"]);
        for (k, v) in [("user.name", "T"), ("user.email", "t@example.invalid"), ("commit.gpgsign", "false")] {
            g(&["config", k, v]);
        }
        std::fs::write(src.join("a.txt"), "a\n").unwrap();
        g(&["add", "a.txt"]);
        g(&["commit", "-q", "-m", "first"]);

        let url = src.to_str().unwrap();
        let cloned = clone(url, &dir, "copy", &Cancel::default()).unwrap();
        assert!(cloned.join("a.txt").exists());
        assert!(check_target(&dir, "copy").unwrap().contains("already exists"));
        assert!(clone(url, &dir, "copy", &Cancel::default()).is_err());
        // A failed clone leaves no folder behind.
        assert!(clone(&dir.join("nope").display().to_string(), &dir, "bad", &Cancel::default()).is_err());
        assert!(!dir.join("bad").exists());
        assert_eq!(check_target(&dir, "a/b").as_deref(), Some("The folder name cannot contain a path"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

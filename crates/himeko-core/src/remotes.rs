//! The repository's remotes themselves: their URLs, and adding, editing and removing one.

use std::collections::BTreeMap;

use anyhow::{Result, bail};

use crate::git;
use crate::repo::Repository;

/// Each remote's fetch URL, by name (a remote without one is left out).
pub fn urls(repo: &Repository) -> Result<BTreeMap<String, String>> {
    // Exit code 1 when nothing matches: no remote has a URL.
    let out = git::run(Some(&repo.root), ["config", "--get-regexp", r"^remote\..*\.url$"]).unwrap_or_default();
    Ok(out
        .lines()
        .filter_map(|line| {
            let (key, url) = line.split_once(' ')?;
            let name = key.strip_prefix("remote.")?.strip_suffix(".url")?;
            Some((name.to_owned(), url.trim().to_owned()))
        })
        .collect())
}

/// Why `name` cannot name a remote, if it cannot (`taken`: the names already used).
pub fn check_name<'a>(name: &str, mut taken: impl Iterator<Item = &'a String>) -> Option<String> {
    if name.is_empty() {
        return Some("Enter a name".into());
    }
    if name.chars().any(char::is_whitespace) {
        return Some("A remote's name cannot contain spaces".into());
    }
    if taken.any(|t| t == name) {
        return Some(format!("There is already a remote named '{name}'"));
    }
    let valid = git::run(None, ["check-ref-format", &format!("refs/remotes/{name}/x")]).is_ok();
    (!valid).then(|| format!("'{name}' is not a valid remote name"))
}

/// Adds a remote; nothing is fetched.
pub fn add(repo: &Repository, name: &str, url: &str) -> Result<()> {
    let url = url.trim();
    if url.is_empty() {
        bail!("Enter the remote's URL");
    }
    git::run(Some(&repo.root), ["remote", "add", "--", name, url])?;
    Ok(())
}

/// Renames `old` to `new` (its remote branches and the branches tracking them follow) and sets
/// its URL.
pub fn edit(repo: &Repository, old: &str, new: &str, url: &str) -> Result<()> {
    let url = url.trim();
    if url.is_empty() {
        bail!("Enter the remote's URL");
    }
    if old != new {
        git::run(Some(&repo.root), ["remote", "rename", "--", old, new])?;
    }
    git::run(Some(&repo.root), ["remote", "set-url", "--", new, url])?;
    Ok(())
}

/// Removes a remote with its remote branches; local branches stay (they stop tracking it).
pub fn remove(repo: &Repository, name: &str) -> Result<()> {
    git::run(Some(&repo.root), ["remote", "remove", "--", name])?;
    Ok(())
}

/// `url` with any password in it hidden (`https://me:secret@host/x` → `https://me:•••@host/x`),
/// for showing.
pub fn shown_url(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else { return url.to_owned() };
    let end = rest.find('/').unwrap_or(rest.len());
    let Some(at) = rest[..end].rfind('@') else { return url.to_owned() };
    match rest[..at].split_once(':') {
        Some((user, _)) => format!("{scheme}://{user}:•••@{}", &rest[at + 1..]),
        None => url.to_owned(),
    }
}

/// The host `url` points at: `github.com` for `https://github.com/o/r`, `git@github.com:o/r` and
/// `ssh://git@github.com/o/r`; `None` for a local path.
pub fn host(url: &str) -> Option<&str> {
    let url = url.trim();
    let rest = match url.split_once("://") {
        Some(("file", _)) => return None,
        Some((_, rest)) => rest,
        // scp-like `user@host:path`; a Windows path (`C:\x`) or a plain path has no host
        None => {
            let (before, _) = url.split_once(':')?;
            if before.contains('/') || before.contains('\\') || before.len() < 2 {
                return None;
            }
            before
        }
    };
    let rest = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let rest = rest.rsplit_once('@').map_or(rest, |(_, host)| host);
    let host = rest.split(':').next().unwrap_or(rest);
    (!host.is_empty()).then_some(host)
}

/// `url` is on GitHub: github.com, or an SSH alias of it such as `github.com-work`.
pub fn is_github(url: &str) -> bool {
    host(url).is_some_and(|h| {
        let h = h.to_ascii_lowercase();
        h == "github.com" || h.starts_with("github.com-") || h.ends_with(".github.com")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_and_github() {
        assert_eq!(host("https://github.com/o/r.git"), Some("github.com"));
        assert_eq!(host("git@github.com:o/r.git"), Some("github.com"));
        assert_eq!(host("ssh://git@github.com:22/o/r"), Some("github.com"));
        assert_eq!(host("https://me:tok@gitlab.example.com/o/r"), Some("gitlab.example.com"));
        assert_eq!(host("/srv/git/r.git"), None);
        assert_eq!(host("C:\\repos\\r"), None);
        assert_eq!(host("file:///srv/r"), None);
        assert!(is_github("git@github.com-work:o/r.git"));
        assert!(!is_github("https://gitlab.com/o/r"));
        assert!(!is_github("https://notgithub.com/o/r"));
    }

    #[test]
    fn hides_passwords() {
        assert_eq!(shown_url("https://me:secret@host.com/x"), "https://me:•••@host.com/x");
        assert_eq!(shown_url("https://host.com/a@b"), "https://host.com/a@b");
        assert_eq!(shown_url("git@github.com:o/r.git"), "git@github.com:o/r.git");
        assert_eq!(shown_url("https://token@host.com/x"), "https://token@host.com/x");
    }

    #[test]
    fn add_edit_remove() {
        let dir = std::env::temp_dir().join(format!("himeko-remotes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        git::run(Some(&dir), ["init", "-q"]).unwrap();
        let repo = Repository::open(&dir).unwrap();
        assert!(urls(&repo).unwrap().is_empty());
        add(&repo, "origin", "https://github.com/o/r.git").unwrap();
        assert_eq!(urls(&repo).unwrap().get("origin").map(String::as_str), Some("https://github.com/o/r.git"));
        let names = urls(&repo).unwrap().into_keys().collect::<Vec<_>>();
        assert!(check_name("origin", names.iter()).unwrap().contains("already"));
        assert!(check_name("bad name", names.iter()).is_some());
        assert!(check_name("a..b", names.iter()).is_some());
        assert_eq!(check_name("upstream", names.iter()), None);
        edit(&repo, "origin", "upstream", "git@gitlab.com:o/r.git").unwrap();
        let now = urls(&repo).unwrap();
        assert_eq!(now.len(), 1);
        assert_eq!(now.get("upstream").map(String::as_str), Some("git@gitlab.com:o/r.git"));
        remove(&repo, "upstream").unwrap();
        assert!(urls(&repo).unwrap().is_empty());
        std::fs::remove_dir_all(dir).ok();
    }
}

//! Finding commits: by message, author or id, and the commits that changed one file.

use anyhow::Result;

use crate::git;
use crate::repo::Repository;

/// Commits (of every branch, remote branch and tag, like the history) whose message or author
/// contains `query` (any case), or whose id starts with it; newest first, at most `limit`.
pub fn commits(repo: &Repository, query: &str, limit: usize) -> Result<Vec<String>> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let root = Some(repo.root.as_path());
    let max = format!("--max-count={limit}");
    let mut found: Vec<(i64, String)> = Vec::new();
    for filter in [format!("--grep={query}"), format!("--author={query}")] {
        let out = git::run(
            root,
            [
                "log",
                "--use-mailmap",
                "--regexp-ignore-case",
                "--fixed-strings",
                "--format=%H %ct",
                max.as_str(),
                filter.as_str(),
                "--exclude=refs/stash",
                "--all",
                "HEAD",
            ],
        )?;
        found.extend(out.lines().filter_map(|l| {
            let (id, time) = l.split_once(' ')?;
            Some((time.parse().ok()?, id.to_owned()))
        }));
    }
    if (4..=40).contains(&query.len()) && query.chars().all(|c| c.is_ascii_hexdigit()) {
        let spec = format!("{query}^{{commit}}");
        if let Ok(id) = git::run(root, ["rev-parse", "--verify", "--quiet", spec.as_str()]) {
            found.push((i64::MAX, id.trim().to_owned())); // an exact id comes first
        }
    }
    found.sort_by_key(|f| std::cmp::Reverse(f.0));
    let mut ids: Vec<String> = Vec::new();
    for (_, id) in found {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids.truncate(limit);
    Ok(ids)
}

/// A commit that changed a file, and the file's path in it (it may have been renamed since).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileCommit {
    pub id: String,
    pub author: String,
    /// Author time, seconds since the Unix epoch.
    pub time: i64,
    pub subject: String,
    pub path: String,
}

/// The commits of HEAD's history that changed `path`, following it through renames; newest
/// first, at most `limit`.
pub fn file_history(repo: &Repository, path: &str, limit: usize) -> Result<Vec<FileCommit>> {
    let max = format!("--max-count={limit}");
    let out = git::run(
        Some(&repo.root),
        [
            "log",
            "--use-mailmap",
            "--follow",
            "--name-only",
            "--format=%x1e%H%x1f%aN%x1f%at%x1f%s",
            max.as_str(),
            "--",
            path,
        ],
    )?;
    Ok(parse_file_history(&out, path))
}

fn parse_file_history(out: &str, path: &str) -> Vec<FileCommit> {
    out.split('\u{1e}')
        .filter_map(|record| {
            let mut lines = record.lines();
            let header = lines.next()?;
            let mut f = header.splitn(4, '\u{1f}');
            let (id, author, time, subject) = (f.next()?, f.next()?, f.next()?, f.next().unwrap_or_default());
            let changed = lines.map(str::trim).find(|l| !l.is_empty()).unwrap_or(path);
            Some(FileCommit {
                id: id.to_owned(),
                author: author.to_owned(),
                time: time.parse().ok()?,
                subject: subject.to_owned(),
                path: changed.to_owned(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_and_file_history() {
        let dir = std::env::temp_dir().join(format!("himeko-search-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let g = |args: &[&str]| git::run(Some(&dir), args).unwrap();
        g(&["init", "-q", "-b", "main"]);
        for (k, v) in [("user.name", "Alice"), ("user.email", "a@example.invalid"), ("commit.gpgsign", "false")] {
            g(&["config", k, v]);
        }
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        g(&["add", "."]);
        g(&["commit", "-q", "-m", "Add the parser"]);
        g(&["mv", "a.txt", "b.txt"]);
        g(&["commit", "-q", "-m", "Rename (it is [b] now)"]);
        g(&["-c", "user.name=Bob", "commit", "-q", "--allow-empty", "-m", "Unrelated"]);
        let repo = Repository::open(&dir).unwrap();

        assert_eq!(commits(&repo, "PARSER", 10).unwrap().len(), 1);
        assert_eq!(commits(&repo, "[b]", 10).unwrap().len(), 1); // not a regex
        let bob = commits(&repo, "bob", 10).unwrap();
        assert_eq!(bob, [g(&["rev-parse", "HEAD"]).trim()]);
        let first = g(&["rev-parse", "HEAD~2"]).trim().to_owned();
        assert_eq!(commits(&repo, &first[..7], 10).unwrap()[0], first);
        assert!(commits(&repo, "   ", 10).unwrap().is_empty());

        let history = file_history(&repo, "b.txt", 10).unwrap();
        let paths: Vec<&str> = history.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(paths, ["b.txt", "a.txt"]);
        assert_eq!(history[1].subject, "Add the parser");
        assert_eq!(history[1].author, "Alice");
        std::fs::remove_dir_all(dir).ok();
    }
}

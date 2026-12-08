//! Branches, remote branches and tags for the sidebar.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::Result;

use crate::git;
use crate::repo::Repository;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Branch {
    /// Short name, e.g. `feature/x`.
    pub name: String,
    /// The commit it points at.
    pub target: String,
    /// The checked-out branch.
    pub is_head: bool,
    /// Its upstream, e.g. `origin/feature/x`.
    pub upstream: Option<String>,
    /// Commits it has that the upstream lacks, and the other way round.
    pub ahead: u32,
    pub behind: u32,
    /// The upstream is configured but no longer exists on the remote.
    pub upstream_gone: bool,
    /// Checked out in another working tree, this one's folder: git will not check it out here or
    /// delete it.
    pub worktree: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteBranch {
    /// Full short name, e.g. `origin/feature/x`.
    pub name: String,
    /// The part after the remote, e.g. `feature/x`.
    pub branch: String,
    pub target: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    pub name: String,
    /// The tagged commit (an annotated tag is peeled to it).
    pub target: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Refs {
    pub branches: Vec<Branch>,
    /// Remote branches by remote name, both sorted; every configured remote is listed, also one
    /// without branches.
    pub remotes: BTreeMap<String, Vec<RemoteBranch>>,
    /// Newest version-like names first (`v1.10` before `v1.9`).
    pub tags: Vec<Tag>,
    /// Newest first.
    pub stashes: Vec<crate::stash::Stash>,
    pub submodules: Vec<crate::submodule::Submodule>,
    /// The repository's other working trees.
    pub worktrees: Vec<crate::worktrees::Worktree>,
    /// The repository's default branch, e.g. `main`: what `origin/HEAD` (or another remote's
    /// HEAD) points at, else a local `main` or `master`. It may have no local branch.
    pub default_branch: Option<String>,
    /// Each remote's fetch URL, by name.
    pub remote_urls: BTreeMap<String, String>,
}

impl Branch {
    /// Checked out here or in another working tree: git will not delete it.
    pub fn checked_out(&self) -> bool {
        self.is_head || self.worktree.is_some()
    }
}

impl Refs {
    /// A remote of the repository is on GitHub (authors' pictures are looked up only then).
    pub fn on_github(&self) -> bool {
        self.remote_urls.values().any(|url| crate::remotes::is_github(url))
    }
}

const FIELD: char = '\u{1f}';

pub fn load(repo: &Repository) -> Result<Refs> {
    let root = Some(repo.root.as_path());
    // Each a git process of its own, run side by side: starting one is what takes the time (most
    // of all through wsl.exe, see `crate::wsl`).
    let (remote_names, out, remote_urls, stashes, submodules, worktrees) = std::thread::scope(|s| {
        let names = s.spawn(|| git::run(root, ["remote"]));
        let urls = s.spawn(|| crate::remotes::urls(repo));
        let stashes = s.spawn(|| crate::stash::list(repo));
        let submodules = s.spawn(|| crate::submodule::list(repo));
        let worktrees = s.spawn(|| crate::worktrees::list(repo));
        let out = git::run(
            root,
            [
                "for-each-ref",
                "--format=%(refname)%1f%(objectname)%1f%(*objectname)%1f%(HEAD)%1f%(upstream:short)%1f%(upstream:track)%1f%(symref)%1f%(worktreepath)",
                "refs/heads",
                "refs/remotes",
                "refs/tags",
            ],
        );
        anyhow::Ok((
            git::joined(names)?,
            out?,
            git::joined(urls)?,
            git::joined(stashes)?,
            git::joined(submodules)?,
            git::joined(worktrees)?,
        ))
    })?;
    let remote_names: Vec<String> = remote_names.lines().map(str::to_owned).collect();
    let mut refs = Refs::default();
    // Default branches named by remotes' HEADs, origin's first.
    let mut remote_heads: Vec<String> = Vec::new();
    for name in &remote_names {
        refs.remotes.entry(name.clone()).or_default();
    }
    for line in out.lines() {
        let f: Vec<&str> = line.split(FIELD).collect();
        let [refname, object, peeled, head, upstream, track, symref, worktree] = f[..] else { continue };
        let target = if peeled.is_empty() { object } else { peeled }.to_owned();
        if let Some(name) = refname.strip_prefix("refs/heads/") {
            let (ahead, behind, upstream_gone) = parse_track(track);
            refs.branches.push(Branch {
                name: name.to_owned(),
                target,
                is_head: head == "*",
                upstream: Some(upstream.to_owned()).filter(|u| !u.is_empty()),
                ahead,
                behind,
                upstream_gone,
                // (the checked-out branch names this working tree)
                worktree: Some(worktree)
                    .filter(|w| !w.is_empty() && head != "*")
                    .map(|w| crate::repo::native_path(crate::wsl::host_path(&repo.root, w))),
            });
        } else if let Some(name) = refname.strip_prefix("refs/remotes/") {
            let Some((remote, branch)) = split_remote(name, &remote_names) else { continue };
            if branch == "HEAD" {
                // Not listed: it only names the remote's default branch.
                let points_to =
                    symref.strip_prefix("refs/remotes/").and_then(|t| t.strip_prefix(remote)?.strip_prefix('/'));
                if let Some(default) = points_to
                    && (remote == "origin" || remote_heads.is_empty())
                {
                    remote_heads.insert(0, default.to_owned());
                }
                continue;
            }
            refs.remotes.entry(remote.to_owned()).or_default().push(RemoteBranch {
                name: name.to_owned(),
                branch: branch.to_owned(),
                target,
            });
        } else if let Some(name) = refname.strip_prefix("refs/tags/") {
            refs.tags.push(Tag { name: name.to_owned(), target });
        }
    }
    refs.tags.sort_by(|a, b| natural_cmp(&b.name, &a.name));
    refs.default_branch = remote_heads.into_iter().next().or_else(|| {
        ["main", "master"].into_iter().find(|n| refs.branches.iter().any(|b| b.name == *n)).map(str::to_owned)
    });
    refs.remote_urls = remote_urls;
    refs.stashes = stashes;
    refs.submodules = submodules;
    refs.worktrees = worktrees;
    Ok(refs)
}

/// `origin/feature/x` → (`origin`, `feature/x`), by the longest matching remote name.
fn split_remote<'a>(name: &'a str, remotes: &[String]) -> Option<(&'a str, &'a str)> {
    remotes
        .iter()
        .filter_map(|r| name.strip_prefix(r.as_str())?.strip_prefix('/').map(|rest| (&name[..r.len()], rest)))
        .max_by_key(|(r, _)| r.len())
}

/// `[ahead 2, behind 1]`, `[ahead 2]`, `[gone]` or empty.
fn parse_track(track: &str) -> (u32, u32, bool) {
    let inner = track.trim().trim_start_matches('[').trim_end_matches(']');
    if inner == "gone" {
        return (0, 0, true);
    }
    let mut ahead_behind = (0, 0);
    for part in inner.split(", ") {
        if let Some(n) = part.strip_prefix("ahead ") {
            ahead_behind.0 = n.parse().unwrap_or(0);
        } else if let Some(n) = part.strip_prefix("behind ") {
            ahead_behind.1 = n.parse().unwrap_or(0);
        }
    }
    (ahead_behind.0, ahead_behind.1, false)
}

/// Compares runs of digits by value, so `v1.10` sorts after `v1.9`.
fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut a, mut b) = (a, b);
    loop {
        match (a.chars().next(), b.chars().next()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, _) => return std::cmp::Ordering::Less,
            (_, None) => return std::cmp::Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let na = a.chars().take_while(char::is_ascii_digit).count();
                let nb = b.chars().take_while(char::is_ascii_digit).count();
                let (da, db) = (a[..na].trim_start_matches('0'), b[..nb].trim_start_matches('0'));
                let ord = da.len().cmp(&db.len()).then_with(|| da.cmp(db));
                if ord.is_ne() {
                    return ord;
                }
                (a, b) = (&a[na..], &b[nb..]);
            }
            (Some(x), Some(y)) => {
                if x != y {
                    return x.cmp(&y);
                }
                (a, b) = (&a[x.len_utf8()..], &b[y.len_utf8()..]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tracking() {
        assert_eq!(parse_track("[ahead 2, behind 1]"), (2, 1, false));
        assert_eq!(parse_track("[behind 3]"), (0, 3, false));
        assert_eq!(parse_track("[gone]"), (0, 0, true));
        assert_eq!(parse_track(""), (0, 0, false));
    }

    #[test]
    fn splits_by_the_longest_remote() {
        let remotes = ["origin".to_owned(), "team".to_owned(), "team/sub".to_owned()];
        assert_eq!(split_remote("team/sub/main", &remotes), Some(("team/sub", "main")));
        assert_eq!(split_remote("origin/feature/x", &remotes), Some(("origin", "feature/x")));
        assert_eq!(split_remote("nope/x", &remotes), None);
    }

    #[test]
    fn sorts_versions_naturally() {
        let mut tags = vec!["v1.9", "v1.10", "v1.2", "v2.0"];
        tags.sort_by(|a, b| natural_cmp(b, a));
        assert_eq!(tags, ["v2.0", "v1.10", "v1.9", "v1.2"]);
    }

    #[test]
    fn loads_from_a_repository() {
        let dir = std::env::temp_dir().join(format!("himeko-refs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| git::run(Some(&dir), args).unwrap();
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "T"]);
        git(&["config", "user.email", "t@example.invalid"]);
        git(&["config", "commit.gpgsign", "false"]);
        git(&["commit", "-q", "--allow-empty", "-m", "one"]);
        git(&["branch", "feature/x"]);
        git(&["tag", "-a", "-m", "release", "v1.0"]);
        git(&["remote", "add", "origin", "https://example.invalid/repo.git"]);
        let repo = Repository::open(&dir).unwrap();
        let refs = load(&repo).unwrap();
        let head = git(&["rev-parse", "HEAD"]).trim().to_owned();
        assert_eq!(
            refs.branches.iter().map(|b| (b.name.as_str(), b.is_head)).collect::<Vec<_>>(),
            [("feature/x", false), ("main", true)]
        );
        assert_eq!(refs.tags, [Tag { name: "v1.0".into(), target: head.clone() }]); // peeled to the commit
        assert!(refs.remotes.get("origin").is_some_and(Vec::is_empty)); // listed without branches
        assert_eq!(refs.default_branch.as_deref(), Some("main")); // no remote HEAD: a local main
        // A remote's HEAD names the default branch.
        git(&["update-ref", "refs/remotes/origin/develop", &head]);
        git(&["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/develop"]);
        let refs = load(&repo).unwrap();
        assert_eq!(refs.default_branch.as_deref(), Some("develop"));
        assert_eq!(refs.remotes["origin"].iter().map(|r| r.branch.as_str()).collect::<Vec<_>>(), ["develop"]);
        // A branch checked out in another working tree names its folder; the current one does not.
        let other = dir.with_extension("wt");
        let _ = std::fs::remove_dir_all(&other);
        git(&["worktree", "add", "-q", other.to_str().unwrap(), "feature/x"]);
        let refs = load(&repo).unwrap();
        let worktrees: Vec<_> =
            refs.branches.iter().map(|b| b.worktree.as_deref().map(crate::repo::folder_name)).collect();
        assert_eq!(worktrees, [other.file_name().map(|n| n.to_string_lossy().into_owned()), None]);
        assert_eq!(refs.worktrees.iter().map(|w| w.branch.as_deref()).collect::<Vec<_>>(), [Some("feature/x")]);
        std::fs::remove_dir_all(other).ok();
        std::fs::remove_dir_all(dir).ok();
    }
}

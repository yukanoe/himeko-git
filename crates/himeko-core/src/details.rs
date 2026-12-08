//! One commit in full: message, people, dates and the files it changes.

use anyhow::{Context as _, Result};

use crate::git;
use crate::repo::Repository;

#[derive(Clone, Debug)]
pub struct CommitDetails {
    pub id: String,
    pub parents: Vec<String>,
    pub author: String,
    pub author_email: String,
    pub author_time: i64,
    pub committer: String,
    pub commit_time: i64,
    /// The whole message: subject, blank line, body.
    pub message: String,
    /// Changes against the first parent (a merge shows what it brought into its branch); for a
    /// root commit, everything it adds.
    pub files: Vec<FileChange>,
    /// A stash's untracked files are kept in a commit of their own (its third parent): that
    /// commit, where their content is read.
    pub untracked_commit: Option<String>,
}

impl CommitDetails {
    /// What the diff is taken against: the first parent, `None` for a root commit.
    pub fn base(&self) -> Option<&str> {
        self.parents.first().map(String::as_str)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
    Renamed,
    Copied,
    /// File type changed (file ↔ symlink ↔ submodule).
    TypeChanged,
    /// Local changes only: a file git does not track yet.
    Untracked,
    /// Local changes only: a file with merge conflicts.
    Conflicted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileChange {
    pub kind: ChangeKind,
    pub path: String,
    /// The path before a rename or copy.
    pub old_path: Option<String>,
}

pub fn load(repo: &Repository, id: &str) -> Result<CommitDetails> {
    let root = Some(repo.root.as_path());
    // The files are read beside the message, against `id^1` (the first parent) without waiting
    // for `git show` to name it: one git process start less on the way (see `crate::wsl`).
    let (out, files_out) = std::thread::scope(|s| {
        let files = s.spawn(|| {
            let first_parent = format!("{id}^1");
            git::run(root, ["diff", "--no-ext-diff", "--name-status", "-z", "-M", &first_parent, id]).or_else(|_| {
                // A root commit: no parent to compare with.
                git::run(root, ["diff-tree", "--root", "-r", "--name-status", "-z", "-M", "--no-commit-id", id])
            })
        });
        let out = git::run(
            root,
            ["show", "-s", "--no-show-signature", "--format=%H%x1f%P%x1f%aN%x1f%aE%x1f%at%x1f%cN%x1f%ct%x1f%B", id],
        );
        anyhow::Ok((out?, git::joined(files)?))
    })?;
    let mut f = out.splitn(8, '\u{1f}');
    let mut next = || f.next().map(str::to_owned).context("Unexpected `git show` output");
    let id = next()?;
    let parents: Vec<String> = next()?.split_whitespace().map(str::to_owned).collect();
    let author = next()?;
    let author_email = next()?;
    let author_time = next()?.parse().unwrap_or(0);
    let committer = next()?;
    let commit_time = next()?.parse().unwrap_or(0);
    let message = next()?.trim_end().to_owned();

    let files = parse_name_status(&files_out);
    Ok(CommitDetails {
        id,
        parents,
        author,
        author_email,
        author_time,
        committer,
        commit_time,
        message,
        files,
        untracked_commit: None,
    })
}

/// `--name-status -z`: `M\0path\0`, and for renames and copies `R100\0old\0new\0`.
pub(crate) fn parse_name_status(out: &str) -> Vec<FileChange> {
    let mut fields = out.split('\0').filter(|s| !s.is_empty());
    let mut files = Vec::new();
    while let Some(status) = fields.next() {
        let kind = match status.as_bytes()[0] {
            b'A' => ChangeKind::Added,
            b'D' => ChangeKind::Deleted,
            b'R' => ChangeKind::Renamed,
            b'C' => ChangeKind::Copied,
            b'T' => ChangeKind::TypeChanged,
            _ => ChangeKind::Modified,
        };
        let Some(first) = fields.next() else { break };
        let change = if matches!(kind, ChangeKind::Renamed | ChangeKind::Copied) {
            let Some(new) = fields.next() else { break };
            FileChange { kind, path: new.to_owned(), old_path: Some(first.to_owned()) }
        } else {
            FileChange { kind, path: first.to_owned(), old_path: None }
        };
        files.push(change);
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_name_status() {
        let files = parse_name_status("M\0src/a.rs\0R087\0old.txt\0new.txt\0A\0b c.md\0");
        assert_eq!(
            files,
            [
                FileChange { kind: ChangeKind::Modified, path: "src/a.rs".into(), old_path: None },
                FileChange { kind: ChangeKind::Renamed, path: "new.txt".into(), old_path: Some("old.txt".into()) },
                FileChange { kind: ChangeKind::Added, path: "b c.md".into(), old_path: None },
            ]
        );
    }
}

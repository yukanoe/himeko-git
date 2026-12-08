use std::io::{BufRead as _, BufReader};
use std::process::{Child, ChildStdout, Stdio};

use anyhow::{Context as _, Result, bail};

use crate::git;
use crate::repo::Repository;

/// A reference pointing at a commit, as shown next to its subject.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefLabel {
    /// The checked-out branch (`HEAD -> main`).
    Head(String),
    /// HEAD pointing straight at the commit (detached).
    DetachedHead,
    Branch(String),
    Remote(String),
    Tag(String),
}

#[derive(Clone, Debug)]
pub struct Commit {
    pub id: String,
    pub parents: Vec<String>,
    pub author: String,
    /// The author's e-mail address, for their avatar.
    pub author_email: String,
    /// Author time, seconds since the Unix epoch.
    pub time: i64,
    pub subject: String,
    pub refs: Vec<RefLabel>,
}

impl Commit {
    pub fn short_id(&self) -> &str {
        &self.id[..self.id.len().min(8)]
    }
}

const FIELD: char = '\u{1f}';

/// Commits of all branches, remote branches, tags and HEAD (stashes left out), newest first in
/// topological order: a commit always comes before its parents, as the graph needs, and a line
/// of history comes in one piece rather than interleaved with others by date, so a branch's
/// commits stay together.
/// Reads everything; a large history is better read with [`LogStream`].
pub fn load(repo: &Repository, max_count: Option<usize>) -> Result<Vec<Commit>> {
    LogStream::start(repo)?.next_batch(max_count.unwrap_or(usize::MAX))
}

/// The history read on demand: `git log` keeps running and is read a batch at a time. While
/// nothing is read git blocks on the full pipe, so a history of hundreds of thousands of commits
/// costs only what has been read. Dropping the stream stops git.
pub struct LogStream {
    child: Option<Child>,
    reader: Option<BufReader<ChildStdout>>,
    done: bool,
}

impl LogStream {
    /// Starts `git log` over the same commits as [`load`].
    pub fn start(repo: &Repository) -> Result<Self> {
        // A repository without any commit has no HEAD to log: an empty history, not an error.
        if git::run(Some(&repo.root), ["rev-parse", "--verify", "--quiet", "HEAD"]).is_err() {
            return Ok(Self { child: None, reader: None, done: true });
        }
        let mut child = git::command(
            Some(&repo.root),
            [
                "-c",
                "log.showSignature=false",
                "log",
                "--topo-order",
                "--decorate=full",
                "--format=%H%x1f%P%x1f%aN%x1f%aE%x1f%at%x1f%D%x1f%s",
                "--exclude=refs/stash",
                "--all",
                "HEAD",
            ],
        )?
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .stdin(Stdio::null())
        .spawn()
        .context("Cannot start git log")?;
        let reader = child.stdout.take().map(BufReader::new);
        Ok(Self { child: Some(child), reader, done: false })
    }

    /// Every commit has been read.
    pub fn is_done(&self) -> bool {
        self.done
    }

    /// Up to `n` more commits; fewer (possibly none) at the end of the history.
    pub fn next_batch(&mut self, n: usize) -> Result<Vec<Commit>> {
        let mut commits = Vec::new();
        let Some(reader) = self.reader.as_mut() else { return Ok(commits) };
        let mut line = Vec::new();
        while commits.len() < n {
            line.clear();
            if reader.read_until(b'\n', &mut line).context("Cannot read git log")? == 0 {
                self.finish()?;
                break;
            }
            let text = String::from_utf8_lossy(&line);
            if let Some(c) = parse_line(text.trim_end_matches(['\n', '\r'])) {
                commits.push(c);
            }
        }
        Ok(commits)
    }

    /// End of output: reap git and report a failure.
    fn finish(&mut self) -> Result<()> {
        self.done = true;
        self.reader = None;
        if let Some(mut child) = self.child.take() {
            let status = child.wait().context("Cannot wait for git log")?;
            if !status.success() {
                bail!("git log failed ({status})");
            }
        }
        Ok(())
    }
}

impl Drop for LogStream {
    fn drop(&mut self) {
        self.reader = None; // closes the pipe: a blocked git gets EPIPE
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn parse_line(line: &str) -> Option<Commit> {
    let mut f = line.splitn(7, FIELD);
    let id = f.next()?.to_owned();
    let parents = f.next()?.split_whitespace().map(str::to_owned).collect();
    let author = f.next()?.to_owned();
    let author_email = f.next()?.to_owned();
    let time = f.next()?.parse().unwrap_or(0);
    let refs = parse_refs(f.next()?);
    let subject = f.next().unwrap_or("").to_owned();
    Some(Commit { id, parents, author, author_email, time, subject, refs })
}

/// `%D` output with `--decorate=full`, e.g. `HEAD -> refs/heads/main, refs/remotes/origin/main,
/// tag: refs/tags/v1.0`. The full names tell local branches (`feature/x`) from remote ones.
/// Remote `HEAD` symrefs (`origin/HEAD`) are left out: they only repeat the remote's default branch.
fn parse_refs(decorations: &str) -> Vec<RefLabel> {
    decorations
        .split(", ")
        .filter_map(|d| {
            Some(if let Some(branch) = d.strip_prefix("HEAD -> refs/heads/") {
                RefLabel::Head(branch.to_owned())
            } else if d == "HEAD" {
                RefLabel::DetachedHead
            } else if let Some(tag) = d.strip_prefix("tag: refs/tags/") {
                RefLabel::Tag(tag.to_owned())
            } else if let Some(branch) = d.strip_prefix("refs/heads/") {
                RefLabel::Branch(branch.to_owned())
            } else {
                let remote = d.strip_prefix("refs/remotes/")?;
                if remote.ends_with("/HEAD") {
                    return None;
                }
                RefLabel::Remote(remote.to_owned())
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_log_line() {
        let line = "abc123\u{1f}p1 p2\u{1f}Himeko\u{1f}himeko@example.invalid\u{1f}1700000000\u{1f}HEAD -> refs/heads/main, refs/remotes/origin/main, \
                    refs/remotes/origin/HEAD, tag: refs/tags/v1, refs/heads/feature/x\u{1f}Merge x";
        let c = parse_line(line).unwrap();
        assert_eq!(c.parents, ["p1", "p2"]);
        assert_eq!(c.author_email, "himeko@example.invalid");
        assert_eq!(c.time, 1_700_000_000);
        assert_eq!(c.subject, "Merge x");
        assert_eq!(
            c.refs,
            [
                RefLabel::Head("main".into()),
                RefLabel::Remote("origin/main".into()),
                RefLabel::Tag("v1".into()),
                RefLabel::Branch("feature/x".into()),
            ]
        );
    }

    #[test]
    fn stream_reads_in_batches() {
        let dir = std::env::temp_dir().join(format!("himeko-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let g = |args: &[&str]| git::run(Some(&dir), args).unwrap();
        g(&["init", "-q", "-b", "main"]);
        g(&["config", "user.name", "T"]);
        g(&["config", "user.email", "t@example.invalid"]);
        g(&["config", "commit.gpgsign", "false"]);
        for i in 0..5 {
            g(&["commit", "-q", "--allow-empty", "-m", &format!("c{i}")]);
        }
        let repo = Repository::open(&dir).unwrap();
        let mut stream = LogStream::start(&repo).unwrap();
        let first = stream.next_batch(2).unwrap();
        assert_eq!(first.iter().map(|c| c.subject.as_str()).collect::<Vec<_>>(), ["c4", "c3"]);
        assert!(!stream.is_done());
        let rest = stream.next_batch(10).unwrap();
        assert_eq!(rest.len(), 3);
        assert!(stream.is_done());
        assert!(stream.next_batch(10).unwrap().is_empty());
        // Dropping a stream that is not done stops git.
        let mut early = LogStream::start(&repo).unwrap();
        early.next_batch(1).unwrap();
        drop(early);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn subject_may_contain_the_separator_free_text() {
        let c = parse_line("a\u{1f}\u{1f}X\u{1f}x@y\u{1f}0\u{1f}\u{1f}fix: a, b -> c").unwrap();
        assert!(c.parents.is_empty() && c.refs.is_empty());
        assert_eq!(c.subject, "fix: a, b -> c");
    }
}

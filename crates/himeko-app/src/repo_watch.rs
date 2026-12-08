//! Reloads the workspace when the repository changes on disk: another git client, a terminal or
//! an editor's git integration moving HEAD, refs, the index or a merge in progress; and refreshes
//! the local changes when files of the working tree change.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, Result};
use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui_kit::{Context, Task};
use notify::{RecommendedWatcher, RecursiveMode, Watcher as _};

use crate::workspace::Workspace;

/// Changes arriving closer together than this are handled as one (a commit writes several files).
const SETTLE: Duration = Duration::from_millis(300);

pub struct RepoWatcher {
    /// The watched git dirs (the git dir and, for a linked worktree, the common dir).
    pub dirs: Vec<PathBuf>,
    _watcher: RecommendedWatcher,
    _task: Task<()>,
}

impl RepoWatcher {
    pub fn start(dirs: Vec<PathBuf>, cx: &mut Context<Workspace>) -> Result<Self> {
        let (tx, mut rx) = mpsc::unbounded::<()>();
        let filter_dirs = dirs.clone();
        let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            if let Ok(event) = event
                && event.paths.iter().any(|p| matters(p, &filter_dirs))
            {
                let _ = tx.unbounded_send(());
            }
        })
        .context("Cannot create a file watcher")?;
        for dir in &dirs {
            watcher.watch(dir, RecursiveMode::Recursive).with_context(|| format!("Cannot watch {}", dir.display()))?;
        }

        let task = cx.spawn(async move |this, cx| {
            while rx.next().await.is_some() {
                // Wait until changes stop for SETTLE, then reload once.
                loop {
                    cx.background_executor().timer(SETTLE).await;
                    let mut more = false;
                    while rx.try_recv().is_ok() {
                        more = true;
                    }
                    if !more {
                        break;
                    }
                }
                if this.update(cx, |this, cx| this.repo_changed(cx)).is_err() {
                    break; // the workspace is gone
                }
            }
        });
        Ok(Self { dirs, _watcher: watcher, _task: task })
    }
}

/// Watches the working tree (not its git dir) and reports edits to files in it, so the list of
/// local changes stays current while another app edits them.
pub struct WorktreeWatcher {
    pub root: PathBuf,
    _watcher: RecommendedWatcher,
    _task: Task<()>,
}

/// Edits closer together than this are handled as one refresh (a build or a save of many files).
const WORKTREE_SETTLE: Duration = Duration::from_millis(600);

impl WorktreeWatcher {
    pub fn start(root: PathBuf, git_dirs: Vec<PathBuf>, cx: &mut Context<Workspace>) -> Result<Self> {
        let (tx, mut rx) = mpsc::unbounded::<()>();
        let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            if let Ok(event) = event
                && !matches!(event.kind, notify::EventKind::Access(_))
                && event.paths.iter().any(|p| in_worktree(p, &git_dirs))
            {
                let _ = tx.unbounded_send(());
            }
        })
        .context("Cannot create a file watcher")?;
        watcher.watch(&root, RecursiveMode::Recursive).with_context(|| format!("Cannot watch {}", root.display()))?;
        let task = cx.spawn(async move |this, cx| {
            while rx.next().await.is_some() {
                loop {
                    cx.background_executor().timer(WORKTREE_SETTLE).await;
                    let mut more = false;
                    while rx.try_recv().is_ok() {
                        more = true;
                    }
                    if !more {
                        break;
                    }
                }
                if this.update(cx, |this, cx| this.worktree_changed(cx)).is_err() {
                    break;
                }
            }
        });
        Ok(Self { root, _watcher: watcher, _task: task })
    }
}

/// A path of the working tree proper: not in a git dir (nor a nested repository's `.git`).
fn in_worktree(path: &Path, git_dirs: &[PathBuf]) -> bool {
    !git_dirs.iter().any(|d| path.starts_with(d)) && !path.components().any(|c| c.as_os_str() == ".git")
}

/// Whether a change to `path` can alter what the app shows: HEAD, the index, MERGE_HEAD,
/// ORIG_HEAD, packed-refs and everything under refs/. Objects, logs, hooks and lock files only
/// accompany those changes (a ref update ends by renaming `x.lock` onto `x`, which is seen).
fn matters(path: &Path, dirs: &[PathBuf]) -> bool {
    let Some(rel) = dirs.iter().find_map(|d| path.strip_prefix(d).ok()) else { return false };
    if rel.extension().is_some_and(|e| e == "lock") {
        return false;
    }
    let mut parts = rel.components().map(|c| c.as_os_str().to_string_lossy());
    match parts.next().as_deref() {
        Some("refs") => true,
        // A rebase records its progress here; `done` and `msgnum` change with each commit.
        Some("rebase-merge" | "rebase-apply") => true,
        Some("HEAD" | "index" | "MERGE_HEAD" | "ORIG_HEAD" | "packed-refs" | "CHERRY_PICK_HEAD" | "REVERT_HEAD") => {
            parts.next().is_none()
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_state_files_matter() {
        let git = PathBuf::from("repo").join(".git");
        let dirs = [git.clone()];
        let m = |rel: &str| matters(&git.join(rel), &dirs);
        assert!(m("HEAD"));
        assert!(m("index"));
        assert!(m("MERGE_HEAD"));
        assert!(m("refs/heads/feature/x"));
        assert!(m("rebase-merge/msgnum"));
        assert!(m("packed-refs"));
        assert!(!m("index.lock"));
        assert!(!m("refs/heads/main.lock"));
        assert!(!m("objects/ab/cdef"));
        assert!(!m("logs/HEAD"));
        assert!(!m("FETCH_HEAD"));
        assert!(!matters(&PathBuf::from("elsewhere/HEAD"), &dirs));
    }

    #[test]
    fn worktree_paths_exclude_git_dirs() {
        let git = PathBuf::from("repo").join(".git");
        let dirs = [git.clone()];
        assert!(in_worktree(&PathBuf::from("repo").join("src").join("a.rs"), &dirs));
        assert!(!in_worktree(&git.join("index"), &dirs));
        assert!(!in_worktree(&PathBuf::from("repo").join("sub").join(".git").join("HEAD"), &dirs));
    }
}

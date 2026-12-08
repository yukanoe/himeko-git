use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};

use crate::git;

/// An opened working tree.
#[derive(Clone, Debug)]
pub struct Repository {
    /// Top-level folder of the working tree.
    pub root: PathBuf,
}

impl Repository {
    /// Opens the repository that contains `path` (the folder itself or any folder inside it).
    pub fn open(path: &Path) -> Result<Self> {
        let out = git::run(Some(path), ["rev-parse", "--show-toplevel"])
            .with_context(|| format!("'{}' is not a git repository", path.display()))?;
        Ok(Self { root: crate::wsl::host_path(path, out.trim()) })
    }

    /// The folder name, shown as the repository's name.
    pub fn name(&self) -> String {
        folder_name(&self.root)
    }

    /// The folders whose changes alter what the app shows: the git dir (HEAD, MERGE_HEAD, index)
    /// and, for a linked worktree, the common dir that holds the refs.
    pub fn git_dirs(&self) -> Result<Vec<PathBuf>> {
        let out = git::run(
            Some(&self.root),
            ["rev-parse", "--absolute-git-dir", "--path-format=absolute", "--git-common-dir"],
        )?;
        let mut dirs: Vec<PathBuf> =
            out.lines().filter(|l| !l.is_empty()).map(|l| crate::wsl::host_path(&self.root, l)).collect();
        dirs.dedup();
        Ok(dirs)
    }

    /// The checked-out branch; `None` when HEAD is detached or the repository has no commit yet.
    pub fn current_branch(&self) -> Option<String> {
        let out = git::run(Some(&self.root), ["symbolic-ref", "--quiet", "--short", "HEAD"]).ok()?;
        Some(out.trim().to_owned()).filter(|b| !b.is_empty())
    }
}

/// The last part of `path`, or all of it when it has none (a drive's root).
pub fn folder_name(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// A folder git printed, written as the system writes it: git gives `D:/x` on Windows, shown as
/// `D:\x`.
pub fn native_path(path: PathBuf) -> PathBuf {
    if cfg!(windows) { PathBuf::from(path.display().to_string().replace('/', "\\")) } else { path }
}

/// The same folder, however git or the user wrote it: `/` or `\`, a trailing separator, and on
/// Windows and macOS any case.
pub fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        let s = p.display().to_string().replace('\\', "/");
        let s = s.trim_end_matches('/').to_owned();
        if cfg!(any(windows, target_os = "macos")) { s.to_lowercase() } else { s }
    };
    norm(a) == norm(b)
}

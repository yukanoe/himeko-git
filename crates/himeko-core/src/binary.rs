//! The two versions of a binary file: their sizes, and for a picture its bytes, to show what a
//! change did where a text diff cannot.

use std::path::PathBuf;

use crate::details::{ChangeKind, CommitDetails, FileChange};
use crate::git;
use crate::repo::Repository;

/// Pictures larger than this are not read: their size is shown, not the picture.
const MAX_PICTURE: u64 = 16 << 20;

/// Where one version of a file is read from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Side {
    /// The change has no such version: an added file has no old one, a deleted file no new one.
    Missing,
    /// A git object, as `rev:path` (or `:path` for the index).
    Object(String),
    /// The file in the working tree, relative to the repository's root.
    WorkTree(String),
}

/// One version of a binary file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub size: u64,
    /// The file's bytes when asked for and not too large.
    pub bytes: Option<Vec<u8>>,
}

/// The old and new versions of a binary file; `None` for a side the change does not have or
/// that could not be read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BinaryChange {
    pub old: Option<Version>,
    pub new: Option<Version>,
}

/// Whether `path` names a picture the app can show, by its extension.
pub fn is_picture(path: &str) -> bool {
    let ext = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico")
}

/// The sides of `file` as `details` lists it: before (the first parent) and after (the commit,
/// or a stash's untracked files).
pub fn commit_sides(details: &CommitDetails, file: &FileChange) -> (Side, Side) {
    let old_path = file.old_path.as_deref().unwrap_or(&file.path);
    if let (Some(untracked), ChangeKind::Untracked) = (&details.untracked_commit, file.kind) {
        return (Side::Missing, Side::Object(format!("{untracked}:{}", file.path)));
    }
    let old = match (details.base(), file.kind) {
        (None, _) | (_, ChangeKind::Added) => Side::Missing,
        (Some(base), _) => Side::Object(format!("{base}:{old_path}")),
    };
    let new = match file.kind {
        ChangeKind::Deleted => Side::Missing,
        _ => Side::Object(format!("{}:{}", details.id, file.path)),
    };
    (old, new)
}

/// The sides of a local change: a staged one is HEAD against the index, an unstaged one the index
/// against the working tree.
pub fn worktree_sides(file: &FileChange, staged: bool) -> (Side, Side) {
    let old_path = file.old_path.as_deref().unwrap_or(&file.path);
    let path = file.path.clone();
    match (staged, file.kind) {
        (true, ChangeKind::Added) => (Side::Missing, Side::Object(format!(":{path}"))),
        (true, ChangeKind::Deleted) => (Side::Object(format!("HEAD:{old_path}")), Side::Missing),
        (true, _) => (Side::Object(format!("HEAD:{old_path}")), Side::Object(format!(":{path}"))),
        (false, ChangeKind::Untracked) => (Side::Missing, Side::WorkTree(path)),
        (false, ChangeKind::Deleted) => (Side::Object(format!(":{path}")), Side::Missing),
        (false, _) => (Side::Object(format!(":{path}")), Side::WorkTree(path)),
    }
}

/// Reads both sides: their sizes, and their bytes too when `with_bytes` (for a picture).
pub fn load(repo: &Repository, (old, new): (Side, Side), with_bytes: bool) -> BinaryChange {
    BinaryChange { old: read(repo, &old, with_bytes), new: read(repo, &new, with_bytes) }
}

/// The text of one version, when the change has it, it is UTF-8 and at most `max` bytes long.
pub fn read_text(repo: &Repository, side: &Side, max: u64) -> Option<String> {
    let bytes = match side {
        Side::Missing => return None,
        Side::Object(object) => {
            let root = Some(repo.root.as_path());
            let size: u64 = git::run(root, ["cat-file", "-s", object.as_str()]).ok()?.trim().parse().ok()?;
            if size > max {
                return None;
            }
            git::run_bytes(root, ["cat-file", "blob", object.as_str()]).ok()?
        }
        Side::WorkTree(path) => {
            let full: PathBuf = repo.root.join(path);
            let size = std::fs::metadata(&full).ok().filter(|m| m.is_file())?.len();
            if size > max {
                return None;
            }
            std::fs::read(&full).ok()?
        }
    };
    String::from_utf8(bytes).ok()
}

fn read(repo: &Repository, side: &Side, with_bytes: bool) -> Option<Version> {
    match side {
        Side::Missing => None,
        Side::Object(object) => {
            let root = Some(repo.root.as_path());
            let size = git::run(root, ["cat-file", "-s", object.as_str()]).ok()?.trim().parse().ok()?;
            let bytes = (with_bytes && size <= MAX_PICTURE)
                .then(|| git::run_bytes(root, ["cat-file", "blob", object.as_str()]).ok())
                .flatten();
            Some(Version { size, bytes })
        }
        Side::WorkTree(path) => {
            let full: PathBuf = repo.root.join(path);
            let size = std::fs::metadata(&full).ok().filter(|m| m.is_file())?.len();
            let bytes = (with_bytes && size <= MAX_PICTURE).then(|| std::fs::read(&full).ok()).flatten();
            Some(Version { size, bytes })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_by_extension() {
        assert!(is_picture("icon/App.PNG"));
        assert!(is_picture("a.b/photo.jpeg"));
        assert!(is_picture("windows/AppIcon.ico"));
        assert!(!is_picture("clip.mp4"));
        assert!(!is_picture("png"));
    }

    #[test]
    fn sides_of_a_commit_and_of_local_changes() {
        let dir = std::env::temp_dir().join(format!("himeko-binary-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let g = |args: &[&str]| git::run(Some(&dir), args).unwrap();
        g(&["init", "-q", "-b", "main"]);
        for (k, v) in [("user.name", "T"), ("user.email", "t@example.invalid"), ("commit.gpgsign", "false")] {
            g(&["config", k, v]);
        }
        std::fs::write(dir.join("a.png"), [0x89, b'P', b'N', b'G', 0, 1]).unwrap();
        g(&["add", "a.png"]);
        g(&["commit", "-q", "-m", "add"]);
        std::fs::write(dir.join("a.png"), [0x89, b'P', b'N', b'G', 0, 1, 2, 3]).unwrap();
        g(&["commit", "-q", "-am", "grow"]);
        let repo = Repository::open(&dir).unwrap();

        let d = crate::details::load(&repo, "HEAD").unwrap();
        let change = load(&repo, commit_sides(&d, &d.files[0]), true);
        assert_eq!(change.old.as_ref().map(|v| v.size), Some(6));
        assert_eq!(change.new.as_ref().map(|v| v.size), Some(8));
        assert_eq!(change.new.unwrap().bytes.unwrap()[7], 3);
        let first = crate::details::load(&repo, "HEAD~1").unwrap();
        let added = load(&repo, commit_sides(&first, &first.files[0]), false);
        assert!(added.old.is_none());
        assert_eq!(added.new, Some(Version { size: 6, bytes: None }));

        // Unstaged: the index against the working tree; staged: HEAD against the index.
        std::fs::write(dir.join("a.png"), [0u8; 10]).unwrap();
        let file = FileChange { kind: ChangeKind::Modified, path: "a.png".into(), old_path: None };
        let unstaged = load(&repo, worktree_sides(&file, false), false);
        assert_eq!((unstaged.old.map(|v| v.size), unstaged.new.map(|v| v.size)), (Some(8), Some(10)));
        g(&["add", "a.png"]);
        let staged = load(&repo, worktree_sides(&file, true), false);
        assert_eq!((staged.old.map(|v| v.size), staged.new.map(|v| v.size)), (Some(8), Some(10)));

        // Text: UTF-8 within the size given, else none.
        std::fs::write(dir.join("b.txt"), "one\ntwo\n").unwrap();
        g(&["add", "b.txt"]);
        assert_eq!(read_text(&repo, &Side::Object(":b.txt".into()), 100).as_deref(), Some("one\ntwo\n"));
        assert_eq!(read_text(&repo, &Side::WorkTree("b.txt".into()), 100).as_deref(), Some("one\ntwo\n"));
        assert_eq!(read_text(&repo, &Side::WorkTree("b.txt".into()), 3), None);
        assert_eq!(read_text(&repo, &Side::Object("HEAD:a.png".into()), 100), None);
        assert_eq!(read_text(&repo, &Side::Missing, 100), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

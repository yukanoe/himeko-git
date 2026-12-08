//! The repositories opened before, listed left of the sidebar, in the order they were added.

use std::path::{Path, PathBuf};

const KEY: &str = "repo";
const PINNED: &str = "pinned_repo";

pub struct RepoList {
    pub repos: Vec<PathBuf>,
    /// Repositories pinned as tabs above the main area, in the order pinned.
    pub pinned: Vec<PathBuf>,
}

impl RepoList {
    pub fn load() -> Self {
        let read = |key| crate::settings::get(key).into_iter().map(PathBuf::from).collect();
        Self { repos: read(KEY), pinned: read(PINNED) }
    }

    fn save(&self) {
        let values = |list: &[PathBuf]| list.iter().map(|p| p.display().to_string()).collect::<Vec<_>>();
        crate::settings::set(KEY, &values(&self.repos));
        crate::settings::set(PINNED, &values(&self.pinned));
    }

    pub fn is_pinned(&self, path: &Path) -> bool {
        self.pinned.iter().any(|p| same_path(p, path))
    }

    /// Pins `path` as the last tab, or unpins it.
    pub fn set_pinned(&mut self, path: &Path, pinned: bool) {
        self.pinned.retain(|p| !same_path(p, path));
        if pinned {
            self.pinned.push(path.to_owned());
        }
        self.save();
    }

    pub fn contains(&self, path: &Path) -> bool {
        self.repos.iter().any(|p| same_path(p, path))
    }

    /// Adds `path` at the end unless it is listed already.
    pub fn add(&mut self, path: &Path) {
        if !self.contains(path) {
            self.repos.push(path.to_owned());
            self.save();
        }
    }

    /// Moves `path` to position `to` of the list (dropped on the repository there: it takes that
    /// one's place).
    pub fn move_repo(&mut self, path: &Path, to: usize) {
        if move_to(&mut self.repos, path, to) {
            self.save();
        }
    }

    /// The same for the tabs.
    pub fn move_pinned(&mut self, path: &Path, to: usize) {
        if move_to(&mut self.pinned, path, to) {
            self.save();
        }
    }

    /// Takes `path` off the list, and off the tabs.
    pub fn remove(&mut self, path: &Path) {
        self.repos.retain(|p| !same_path(p, path));
        self.pinned.retain(|p| !same_path(p, path));
        self.save();
    }
}

/// Moves `path` within `list` to index `to` (clamped); false when it is not there or stays put.
fn move_to(list: &mut Vec<PathBuf>, path: &Path, to: usize) -> bool {
    let Some(from) = list.iter().position(|p| same_path(p, path)) else { return false };
    let to = to.min(list.len() - 1);
    if from == to {
        return false;
    }
    let moved = list.remove(from);
    list.insert(to, moved);
    true
}

pub use himeko_core::repo::same_path;

/// The name shown for a repository: its folder name.
pub use himeko_core::repo::folder_name as name;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_takes_the_place_of_the_target() {
        let mut list: Vec<PathBuf> = ["a", "b", "c", "d"].map(PathBuf::from).to_vec();
        assert!(move_to(&mut list, Path::new("a"), 2)); // down: after the one it is dropped on
        assert_eq!(list, ["b", "c", "a", "d"].map(PathBuf::from));
        assert!(move_to(&mut list, Path::new("d"), 0)); // up: before it
        assert_eq!(list, ["d", "b", "c", "a"].map(PathBuf::from));
        assert!(!move_to(&mut list, Path::new("b"), 1));
        assert!(!move_to(&mut list, Path::new("x"), 0));
        assert!(move_to(&mut list, Path::new("d"), 99)); // clamped to the end
        assert_eq!(list, ["b", "c", "a", "d"].map(PathBuf::from));
    }

    #[test]
    fn separators_do_not_matter() {
        assert!(same_path(Path::new("D:/work/repo"), Path::new(r"D:\work\repo\")));
        assert!(!same_path(Path::new("D:/work/repo"), Path::new("D:/work/repo2")));
    }
}

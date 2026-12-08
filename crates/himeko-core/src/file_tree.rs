//! A commit's changed files as a folder tree, flattened into the rows to show.

use std::collections::HashSet;

/// One row of the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeRow {
    /// A folder; `path` is its full path with a trailing `/` (the key for folding).
    Folder { path: String, name: String, depth: usize, folded: bool },
    /// The file at `index` in the list the tree was built from.
    File { index: usize, name: String, depth: usize },
}

#[derive(Default)]
struct Folder<'a> {
    folders: Vec<(&'a str, Folder<'a>)>,
    files: Vec<(&'a str, usize)>,
}

impl<'a> Folder<'a> {
    fn add(&mut self, parts: &[&'a str], index: usize) {
        match parts {
            [name] => self.files.push((name, index)),
            [dir, rest @ ..] => {
                let at = match self.folders.iter().position(|(n, _)| n == dir) {
                    Some(at) => at,
                    None => {
                        self.folders.push((dir, Folder::default()));
                        self.folders.len() - 1
                    }
                };
                self.folders[at].1.add(rest, index);
            }
            [] => {}
        }
    }

    fn flatten(mut self, prefix: &str, depth: usize, folded: &HashSet<String>, rows: &mut Vec<TreeRow>) {
        self.folders.sort_by(|a, b| sort_key(a.0).cmp(&sort_key(b.0)));
        self.files.sort_by(|a, b| sort_key(a.0).cmp(&sort_key(b.0)));
        for (name, folder) in self.folders {
            let path = format!("{prefix}{name}/");
            let is_folded = folded.contains(&path);
            rows.push(TreeRow::Folder { path: path.clone(), name: name.to_owned(), depth, folded: is_folded });
            if !is_folded {
                folder.flatten(&path, depth + 1, folded, rows);
            }
        }
        for (name, index) in self.files {
            rows.push(TreeRow::File { index, name: name.to_owned(), depth });
        }
    }
}

/// Case-insensitive first, so `README` and `readme` sit together, then exact.
fn sort_key(name: &str) -> (String, &str) {
    (name.to_lowercase(), name)
}

/// Rows for `paths` (`/`-separated): folders first, then files, each by name; the content of
/// folders in `folded` (keys as in [`TreeRow::Folder::path`]) is left out.
pub fn rows<'a>(paths: impl IntoIterator<Item = &'a str>, folded: &HashSet<String>) -> Vec<TreeRow> {
    let mut root = Folder::default();
    for (index, path) in paths.into_iter().enumerate() {
        let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
        root.add(&parts, index);
    }
    let mut rows = Vec::new();
    root.flatten("", 0, folded, &mut rows);
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn show(rows: &[TreeRow]) -> Vec<String> {
        rows.iter()
            .map(|r| match r {
                TreeRow::Folder { name, depth, folded, .. } => {
                    format!("{}{}{name}/", "  ".repeat(*depth), if *folded { "+" } else { "" })
                }
                TreeRow::File { index, name, depth } => format!("{}{name}#{index}", "  ".repeat(*depth)),
            })
            .collect()
    }

    const PATHS: [&str; 6] = ["src/b.rs", "Cargo.toml", "src/a/x.rs", "src/A.rs", "docs/z.md", "src/a/y.rs"];

    #[test]
    fn folders_first_then_files_by_name() {
        assert_eq!(
            show(&rows(PATHS, &HashSet::new())),
            ["docs/", "  z.md#4", "src/", "  a/", "    x.rs#2", "    y.rs#5", "  A.rs#3", "  b.rs#0", "Cargo.toml#1"]
        );
    }

    #[test]
    fn folded_folder_hides_its_content() {
        let folded = HashSet::from(["src/a/".to_owned(), "docs/".to_owned()]);
        assert_eq!(show(&rows(PATHS, &folded)), ["+docs/", "src/", "  +a/", "  A.rs#3", "  b.rs#0", "Cargo.toml#1"]);
    }

    #[test]
    fn folder_keys_are_full_paths() {
        let rows = rows(["a/b/c.txt"], &HashSet::new());
        assert!(matches!(&rows[1], TreeRow::Folder { path, .. } if path == "a/b/"));
    }
}

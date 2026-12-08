//! The submodules of a repository, to list them and open one as a repository of its own.

use anyhow::Result;

use crate::git;
use crate::repo::Repository;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Submodule {
    /// Its folder, relative to the superproject's root.
    pub path: String,
    /// Checked out (`git submodule update --init` has run); only then can it be opened.
    pub initialized: bool,
    /// Its checkout is not at the commit the superproject records.
    pub modified: bool,
    /// Has merge conflicts in the superproject.
    pub conflicted: bool,
}

pub fn list(repo: &Repository) -> Result<Vec<Submodule>> {
    if !repo.root.join(".gitmodules").is_file() {
        return Ok(Vec::new());
    }
    Ok(parse(&git::run(Some(&repo.root), ["submodule", "status"])?))
}

/// ` <sha> <path> (<describe>)`, the first character one of ` -+U`.
fn parse(out: &str) -> Vec<Submodule> {
    out.lines()
        .filter_map(|line| {
            let state = line.chars().next()?;
            let (_sha, path) = line[state.len_utf8()..].split_once(' ')?;

            // Drop the trailing " (describe)" when there is one.
            let path = match path.rfind(" (") {
                Some(i) if path.ends_with(')') => &path[..i],
                _ => path,
            };
            Some(Submodule {
                path: path.to_owned(),
                initialized: state != '-',
                modified: state == '+',
                conflicted: state == 'U',
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_status() {
        let out = " 1111111111111111111111111111111111111111 libs/a (v1.0)\n-2222222222222222222222222222222222222222 libs/b\n+3333333333333333333333333333333333333333 with space (heads/main)\n";
        let subs = parse(out);
        assert_eq!(subs.iter().map(|s| s.path.as_str()).collect::<Vec<_>>(), ["libs/a", "libs/b", "with space"]);
        assert_eq!(
            subs.iter().map(|s| (s.initialized, s.modified)).collect::<Vec<_>>(),
            [(true, false), (false, false), (true, true)]
        );
    }
}

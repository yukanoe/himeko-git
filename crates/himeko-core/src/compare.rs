//! Two branches compared as a pull request would be: what `to` changes since it left `from`.

use anyhow::{Context as _, Result};

use crate::details::{self, CommitDetails};
use crate::git;
use crate::repo::Repository;

/// The files `to` changes since its merge base with `from` (`git diff from...to`), shaped as a
/// commit's details so the same file tree and diffs show them: `id` is `to`'s commit, the only
/// parent the merge base. Changes made on `from` after they diverged are left out. Unrelated
/// histories (no merge base) are compared as they stand.
pub fn details(repo: &Repository, from: &str, to: &str) -> Result<CommitDetails> {
    let root = Some(repo.root.as_path());
    let commit = |name: &str| -> Result<String> {
        let out = git::run(root, ["rev-parse", "--verify", "--quiet", &format!("{name}^{{commit}}")])
            .with_context(|| format!("No commit named {name}"))?;
        Ok(out.trim().to_owned())
    };
    let (from_id, to_id) = (commit(from)?, commit(to)?);
    let base = git::run(root, ["merge-base", &from_id, &to_id]).map(|out| out.trim().to_owned()).unwrap_or(from_id);
    let files = git::run(root, ["diff", "--no-ext-diff", "--name-status", "-z", "-M", &base, &to_id])?;
    Ok(CommitDetails {
        id: to_id,
        parents: vec![base],
        author: String::new(),
        author_email: String::new(),
        author_time: 0,
        committer: String::new(),
        commit_time: 0,
        message: format!("{to} since {from}"),
        files: details::parse_name_status(&files),
        untracked_commit: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::details::ChangeKind;

    #[test]
    fn only_what_the_branch_changes() {
        let dir = std::env::temp_dir().join(format!("himeko-compare-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let g = |args: &[&str]| git::run(Some(&dir), args).unwrap();
        g(&["init", "-q", "-b", "main"]);
        for (k, v) in [("user.name", "T"), ("user.email", "t@example.invalid"), ("commit.gpgsign", "false")] {
            g(&["config", k, v]);
        }
        let commit = |file: &str, text: &str| {
            std::fs::write(dir.join(file), text).unwrap();
            g(&["add", file]);
            g(&["commit", "-q", "-m", file]);
        };
        commit("shared.txt", "one\n");
        g(&["checkout", "-q", "-b", "feature"]);
        commit("shared.txt", "two\n");
        commit("feature.txt", "new\n");
        g(&["checkout", "-q", "main"]);
        commit("main-only.txt", "later on main\n");

        let repo = Repository::open(&dir).unwrap();
        let d = details(&repo, "main", "feature").unwrap();
        let mut files: Vec<_> = d.files.iter().map(|f| (f.path.as_str(), f.kind)).collect();
        files.sort_by_key(|f| f.0);
        assert_eq!(files, [("feature.txt", ChangeKind::Added), ("shared.txt", ChangeKind::Modified)]);
        let diff = crate::diff::of(&repo, &d, &d.files[0], Default::default()).unwrap();
        assert!(matches!(diff, crate::diff::FileDiff::Text(_)));

        // The other way round: only what main did since feature left it.
        let back = details(&repo, "feature", "main").unwrap();
        assert_eq!(back.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["main-only.txt"]);
        assert!(details(&repo, "main", "no-such-branch").is_err());

        // From a tag (an annotated one too): what the branch gained since it.
        g(&["tag", "-a", "-m", "release", "v1", "feature~1"]);
        let since = details(&repo, "v1", "feature").unwrap();
        assert_eq!(since.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["feature.txt"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

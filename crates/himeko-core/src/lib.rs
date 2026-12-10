//! Everything HimekoGit knows about git, with no UI. Every operation runs the system `git` CLI,
//! so hooks, config and credential helpers behave as on the command line.

pub mod askpass;
pub mod avatar;
pub mod binary;
pub mod clone;
pub mod compare;
pub mod details;
pub mod diff;
pub mod file_tree;
pub mod fold;
pub mod git;
pub mod gone;
pub mod gpg;
pub mod graph;
pub mod log;
pub mod merge;
pub mod ops;
pub mod rebase;
pub mod refs;
pub mod remote;
pub mod remotes;
pub mod repo;
pub mod search;
pub mod stash;
pub mod submodule;
pub mod worktree;
pub mod worktrees;
pub mod wsl;

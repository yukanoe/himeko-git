//! The repository's other working trees, from the sidebar: open one, or delete one once its work
//! is done.

use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::{Context, Window};
use himeko_core::worktrees::{self, Worktree};

use super::{Report, Workspace};

impl Workspace {
    /// Asks, then deletes `worktree`'s folder; its branch stays. When git refuses because the
    /// worktree has local changes, asks again whether to throw them away.
    pub(crate) fn delete_worktree(&mut self, worktree: Worktree, window: &mut Window, cx: &mut Context<Self>) {
        let name = worktree.name();
        let description = if worktree.missing {
            "Its folder is gone already: only what git keeps about it is deleted.".to_owned()
        } else {
            let kept = worktree.branch.as_ref().map_or(String::new(), |b| format!(" The branch {b} stays."));
            format!("Its folder {} is deleted.{kept}", worktree.path.display())
        };
        self.confirm(
            format!("Delete the worktree {name}?").into(),
            description.into(),
            "Delete",
            Rc::new(move |this, window, cx| {
                let (worktree, has_changes) = (worktree.clone(), Arc::new(AtomicBool::new(false)));
                let (flag, again) = (has_changes.clone(), worktree.clone());
                this.run_op_then(
                    move |repo| match worktrees::remove(repo, &worktree, false) {
                        Err(e) if format!("{e:#}").contains(worktrees::HAS_CHANGES) => {
                            flag.store(true, Ordering::SeqCst);
                            Ok(Report::Quiet)
                        }
                        other => other.map(Report::Done),
                    },
                    move |this, _, window, cx| {
                        if has_changes.load(Ordering::SeqCst) {
                            this.force_delete_worktree(again.clone(), window, cx);
                        }
                    },
                    window,
                    cx,
                );
            }),
            window,
            cx,
        );
    }

    fn force_delete_worktree(&mut self, worktree: Worktree, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm(
            format!("{} has local changes", worktree.name()).into(),
            "Its changed and new files are not committed. If you delete it anyway, they are lost.".into(),
            "Delete anyway",
            Rc::new(move |this, window, cx| {
                let worktree = worktree.clone();
                this.run_op(move |repo| worktrees::remove(repo, &worktree, true).map(Report::Done), window, cx);
            }),
            window,
            cx,
        );
    }
}

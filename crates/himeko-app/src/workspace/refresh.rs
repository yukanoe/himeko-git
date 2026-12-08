//! Keeping the view current without the user asking: the local changes follow edits in the
//! working tree, and the remotes are fetched every 30 minutes (Settings › General: how often, or never).

use std::time::{Duration, Instant};

use gpui_kit::{Context, Task, Window};
use himeko_core::{remote, worktree};

use super::{NetKind, View, Workspace};
use crate::commit_list::RefsState;

/// How often the automatic fetch checks whether one is due.
const TICK: Duration = Duration::from_secs(20);

/// Fetches the current repository whenever the chosen interval has passed since the last fetch
/// (the first one shortly after a repository is opened), unless a fetch, pull or push or another
/// operation is running.
pub fn auto_fetch_loop(window: &mut Window, cx: &mut Context<Workspace>) -> Task<()> {
    cx.spawn_in(window, async move |this, cx| {
        loop {
            cx.background_executor().timer(TICK).await;
            let alive = this.update_in(cx, |this, window, cx| {
                let minutes = crate::prefs::get(cx).auto_fetch_minutes;
                let due = this.last_fetch.is_none_or(|t| t.elapsed() >= Duration::from_secs(60 * minutes as u64));
                let has_remote = this.history().is_some_and(|h| !h.refs.remotes.is_empty());
                if minutes > 0 && due && has_remote && this.net.is_none() && this.ops_running == 0 {
                    this.run_net_with(NetKind::Fetch, true, remote::fetch, window, cx);
                }
            });
            if alive.is_err() {
                break; // the window is gone
            }
        }
    })
}

impl Workspace {
    /// The window is focused again, maybe after another git client or a terminal changed the
    /// repository: reads the whole history again only when HEAD, a ref or a merge or rebase in
    /// progress changed, and else only the local changes. Reading it all (`git log --topo-order`
    /// walks the whole history) on every return to the window is what costs, in a large
    /// repository or one inside WSL.
    pub(crate) fn refresh_on_focus(&mut self, cx: &mut Context<Self>) {
        if self.opening.is_some() {
            return;
        }
        let Some(history) = self.history() else { return };
        let repo = history.repo.clone();
        self._focus_check = Some(cx.spawn(async move |this, cx| {
            let state = cx.background_executor().spawn(async move { RefsState::read(&repo) }).await;
            this.update(cx, |this, cx| {
                if this.ops_running > 0 {
                    return; // an operation started meanwhile reloads when it ends
                }
                match state {
                    Ok(state) if this.history().is_some_and(|h| h.shows(&state)) => this.worktree_changed(cx),
                    _ => this.reload(cx),
                }
            })
            .ok();
        }));
    }

    /// Files of the working tree changed: read the local changes again (not the whole history).
    /// Skipped while an operation of the app runs, since it reloads everything when done.
    pub(crate) fn worktree_changed(&mut self, cx: &mut Context<Self>) {
        if self.ops_running > 0 || self.quiet_until.is_some_and(|t| Instant::now() < t) {
            return;
        }
        let Some(history) = self.history() else { return };
        let repo = history.repo.clone();
        self._status_load = Some(cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { worktree::status(&repo) }).await;
            this.update(cx, |this, cx| {
                let Ok(changes) = result else { return };
                let Some(history) = this.state_history_mut() else { return };
                let same = history.changes == changes;
                history.changes = changes;
                // The shown diff may have changed even when the list did not.
                if this.view == View::Changes {
                    this.reselect_change(cx);
                } else if same {
                    return;
                }
                cx.notify();
            })
            .ok();
        }));
    }
}

//! Keyboard shortcuts: the actions, their keys, and what the workspace does on each.

use gpui_kit::{App, Context, InteractiveElement as _, KeyBinding};

use super::{CopyTarget, View, Workspace};

gpui_kit::actions!(
    himeko,
    [
        /// Reads the repository again (F5).
        Refresh,
        /// Puts the cursor in the history's search box.
        Find,
        /// Opens the find box above the diff on screen.
        FindInDiff,
        /// Picks a repository folder to open.
        OpenRepository,
        /// Shows the history.
        ShowHistory,
        /// Shows the local changes.
        ShowChanges,
        /// Selects the commit above the selected one.
        SelectPrevious,
        /// Selects the commit below.
        SelectNext,
        Fetch,
        Pull,
        Push,
        /// Opens the dialog for a new branch at the selected commit.
        NewBranch,
        /// Opens the Settings dialog.
        OpenSettings,
        /// Copies what was clicked last: a commit's full id, a ref's name or a repository's path.
        CopySelection,
        /// Gives the selected commit's files and diffs the whole window, or takes it back.
        ToggleWide,
        /// Closes the diff's find box, else goes back from a widened commit to the history (Esc).
        Narrow,
        /// Gives the selected commit (or a comparison) the whole window (Enter, Right).
        Widen,
        /// Takes the whole window back, keeping a comparison open (Left).
        Unwiden,
    ]
);

/// The key context of the main window, under which the shortcuts apply.
pub const CONTEXT: &str = "HimekoWorkspace";

/// `key` with the platform's main modifier: Cmd on macOS, Ctrl elsewhere.
macro_rules! primary {
    ($key:literal) => {
        if cfg!(target_os = "macos") { concat!("cmd-", $key) } else { concat!("ctrl-", $key) }
    };
}

pub fn bind(cx: &mut App) {
    let ctx = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("f5", Refresh, ctx),
        KeyBinding::new(primary!("r"), Refresh, ctx),
        KeyBinding::new(primary!("f"), Find, ctx),
        KeyBinding::new(primary!("alt-f"), FindInDiff, ctx),
        KeyBinding::new(primary!("o"), OpenRepository, ctx),
        KeyBinding::new(primary!("1"), ShowHistory, ctx),
        KeyBinding::new(primary!("2"), ShowChanges, ctx),
        KeyBinding::new("up", SelectPrevious, ctx),
        KeyBinding::new("down", SelectNext, ctx),
        KeyBinding::new(primary!("shift-f"), Fetch, ctx),
        KeyBinding::new(primary!("shift-l"), Pull, ctx),
        KeyBinding::new(primary!("shift-p"), Push, ctx),
        KeyBinding::new(primary!("b"), NewBranch, ctx),
        KeyBinding::new(primary!(","), OpenSettings, ctx),
        // Text boxes have their own Cmd/Ctrl+C, which wins while one has the keyboard.
        KeyBinding::new(primary!("c"), CopySelection, ctx),
        KeyBinding::new(primary!("shift-e"), ToggleWide, ctx),
        KeyBinding::new("escape", Narrow, ctx),
        // With Up and Down, the arrows walk through commits: Right goes in, Left comes back out.
        KeyBinding::new("enter", Widen, ctx),
        KeyBinding::new("right", Widen, ctx),
        KeyBinding::new("left", Unwiden, ctx),
    ]);
}

impl Workspace {
    /// Hooks every shortcut's action to `root`, the window's outermost element.
    pub(super) fn on_actions(&self, root: gpui_kit::Div, cx: &mut Context<Self>) -> gpui_kit::Div {
        root.on_action(cx.listener(|this, _: &Refresh, _, cx| this.reload(cx)))
            .on_action(cx.listener(|this, _: &Find, window, cx| {
                // The search box is in the history: show it.
                this.narrow(cx);
                this.set_view(View::History, cx);
                this.focus_search(window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenRepository, _, cx| this.prompt_open(cx)))
            .on_action(cx.listener(|this, _: &ShowHistory, _, cx| this.set_view(View::History, cx)))
            .on_action(cx.listener(|this, _: &ShowChanges, _, cx| this.set_view(View::Changes, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.select_step(-1, cx)))
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.select_step(1, cx)))
            .on_action(cx.listener(|this, _: &Fetch, window, cx| this.fetch(window, cx)))
            .on_action(cx.listener(|this, _: &Pull, window, cx| this.pull(window, cx)))
            .on_action(cx.listener(|this, _: &Push, window, cx| this.push(window, cx)))
            .on_action(|_: &OpenSettings, _, cx| crate::settings_window::open(cx))
            .on_action(cx.listener(|this, _: &ToggleWide, _, cx| this.toggle_wide(cx)))
            .on_action(cx.listener(|this, _: &Widen, _, cx| this.set_wide(true, cx)))
            .on_action(cx.listener(|this, _: &Unwiden, _, cx| this.set_wide(false, cx)))
            .on_action(cx.listener(|this, _: &FindInDiff, window, cx| this.open_diff_find(window, cx)))
            .on_action(cx.listener(|this, _: &Narrow, window, cx| {
                // The innermost first: the find box, then a comparison, then a widened commit.
                if !this.close_diff_find(window, cx) {
                    if this.compare.is_some() {
                        this.close_compare(cx);
                    } else {
                        this.narrow(cx);
                    }
                }
            }))
            .on_action(cx.listener(|this, _: &CopySelection, window, cx| this.copy_selection(window, cx)))
            .on_action(cx.listener(|this, _: &NewBranch, window, cx| {
                if this.history().is_some_and(|h| !h.commits.is_empty()) {
                    this.open_new_branch(None, window, cx);
                }
            }))
    }

    /// Selects the commit `delta` rows above (negative) or below the selected one, and keeps it
    /// in view.
    fn select_step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.view != View::History {
            return;
        }
        let Some(count) = self.history().map(|h| h.commits.len()).filter(|&n| n > 0) else { return };
        let ix = match self.selected {
            Some(ix) => (ix as isize + delta).clamp(0, count as isize - 1) as usize,
            None => 0,
        };
        self.copy_target = CopyTarget::Selection;
        self.select_commit(ix, cx);
        self.commit_scroll.scroll_to_item(ix, gpui_kit::ScrollStrategy::Nearest);
        cx.notify();
    }

    /// What a click makes Cmd/Ctrl+C copy. Takes the keyboard back from a text box, so the
    /// shortcut reaches the window.
    pub(crate) fn set_copy_target(
        &mut self,
        target: CopyTarget,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) {
        self.copy_target = target;
        self.focus.focus(window, cx);
    }

    fn copy_selection(&mut self, window: &mut gpui_kit::Window, cx: &mut Context<Self>) {
        // Text the mouse selected (the commit's message, say) wins over the clicked item.
        let selected = gpui_kit::base::TextSelection::selected_text(window, cx);
        let selected = selected.trim();
        if !selected.is_empty() {
            self.copy(selected.to_owned(), window, cx);
            return;
        }
        let text = match &self.copy_target {
            CopyTarget::Name(name) => Some(name.clone()),
            CopyTarget::Path(path) => Some(path.display().to_string()),
            CopyTarget::Selection if self.view != View::History => None,
            CopyTarget::Selection => match (&self.stash, self.selected, self.history()) {
                (Some(stash), _, _) => Some(stash.name()),
                (None, Some(ix), Some(history)) => history.commits.get(ix).map(|c| c.id.clone()),
                _ => None,
            },
        };
        if let Some(text) = text {
            self.copy(text, window, cx);
        }
    }
}

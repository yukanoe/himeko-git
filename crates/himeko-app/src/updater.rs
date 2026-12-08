//! Updates from the GitHub releases, through Velopack. A copy installed by the release's
//! installer (Setup.exe on Windows, the disk image's app on macOS) looks for a newer release
//! soon after it starts and then every few hours, downloads it in the background, and the title
//! bar offers to restart into it; an update not applied by then is applied at the next start.
//! Any other copy (`cargo run`, the zip of windows/build.ps1, macos/build.sh) never updates.
//!
//! `HIMEKO_FAKE_UPDATE=1` walks a copy through a check, a download and "ready" without the
//! network, to see the states in the app.

use std::sync::Mutex;
use std::sync::mpsc::channel;
use std::time::Duration;

use gpui_kit::App;
use velopack::sources::GithubSource;
use velopack::{UpdateCheck, UpdateInfo, UpdateManager, VelopackApp};

const REPO: &str = env!("CARGO_PKG_REPOSITORY");

/// The first check, after the app has settled.
const FIRST_CHECK: Duration = Duration::from_secs(30);
/// Then: one request to GitHub each time (60 an hour are allowed without a token).
const CHECK_EVERY: Duration = Duration::from_secs(4 * 3600);

/// First thing in `main`: Velopack's install, update and uninstall hooks run here and exit, and
/// an update downloaded before is applied (the app then starts again, on the new version).
pub fn startup() {
    VelopackApp::build().run();
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// Not installed by the release's installer: no updates.
    NotInstalled,
    /// Nothing looked for yet.
    Idle,
    Checking,
    UpToDate,
    /// Found by a check that was not to download it (automatic downloads are off).
    Available(String),
    /// The version, and how much of it has arrived, in percent.
    Downloading(String, u8),
    /// Downloaded: applied by a restart, or at the next start.
    Ready(String),
    Failed(String),
}

static STATE: Mutex<State> = Mutex::new(State::Idle);
/// The update a check found and left for the Download button.
static AVAILABLE: Mutex<Option<UpdateInfo>> = Mutex::new(None);

pub fn state() -> State {
    STATE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn set(state: State) {
    *STATE.lock().unwrap_or_else(|e| e.into_inner()) = state;
}

/// A check or a download is running.
pub fn busy() -> bool {
    matches!(state(), State::Checking | State::Downloading(..))
}

fn fake() -> bool {
    std::env::var_os("HIMEKO_FAKE_UPDATE").is_some()
}

fn manager() -> Option<UpdateManager> {
    UpdateManager::new(GithubSource::new(REPO, None, false), None, None).ok()
}

/// This copy's version: Velopack's when it installed it, else the crate's. Read once.
pub fn version() -> &'static str {
    static VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    VERSION.get_or_init(|| {
        manager().map(|m| m.get_current_version_as_string()).unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned())
    })
}

/// Whether the delta packages from this version to the newest are less to download than the
/// full package. Velopack chains every delta between the two versions, so a copy several
/// releases behind could download more than the full package would be.
pub fn deltas_are_smaller(deltas: &[u64], full: u64) -> bool {
    !deltas.is_empty() && deltas.iter().fold(0u64, |sum, d| sum.saturating_add(*d)) < full
}

/// Looks for a newer release and, with `download`, downloads it. Blocking: off the UI thread.
pub fn check(download: bool) {
    if fake() {
        set(State::Checking);
        std::thread::sleep(Duration::from_millis(1200));
        if download {
            fake_download();
        } else {
            set(State::Available("9.9.9".into()));
        }
        return;
    }
    let Some(manager) = manager() else {
        set(State::NotInstalled);
        return;
    };
    if let Some(ready) = manager.get_update_pending_restart() {
        set(State::Ready(ready.Version));
        return;
    }
    set(State::Checking);
    match manager.check_for_updates() {
        Ok(UpdateCheck::UpdateAvailable(mut info)) => {
            let deltas: Vec<u64> = info.DeltasToTarget.iter().map(|d| d.Size).collect();
            if !deltas.is_empty() && !deltas_are_smaller(&deltas, info.TargetFullRelease.Size) {
                info.DeltasToTarget.clear();
                info.BaseRelease = None;
            }
            if download {
                fetch(&manager, &info);
            } else {
                let version = info.TargetFullRelease.Version.clone();
                *AVAILABLE.lock().unwrap_or_else(|e| e.into_inner()) = Some(*info);
                set(State::Available(version));
            }
        }
        Ok(_) => set(State::UpToDate),
        Err(e) => set(State::Failed(e.to_string())),
    }
}

/// Downloads the update a check found and left, or checks again and downloads. Blocking.
pub fn download_available() {
    if fake() {
        return fake_download();
    }
    let kept = AVAILABLE.lock().unwrap_or_else(|e| e.into_inner()).take();
    match (kept, manager()) {
        (Some(info), Some(manager)) => fetch(&manager, &info),
        _ => check(true),
    }
}

fn fetch(manager: &UpdateManager, info: &UpdateInfo) {
    let version = info.TargetFullRelease.Version.clone();
    set(State::Downloading(version.clone(), 0));
    let (progress, percents) = channel::<i16>();
    let shown = version.clone();
    let follow = std::thread::spawn(move || {
        for percent in percents {
            set(State::Downloading(shown.clone(), percent.clamp(0, 100) as u8));
        }
    });
    let result = manager.download_updates(info, Some(progress));
    let _ = follow.join();
    match result {
        Ok(()) => set(State::Ready(version)),
        Err(e) => set(State::Failed(e.to_string())),
    }
}

fn fake_download() {
    for percent in (0..=100).step_by(5) {
        set(State::Downloading("9.9.9".into(), percent));
        std::thread::sleep(Duration::from_millis(100));
    }
    set(State::Ready("9.9.9".into()));
}

/// Quits and starts again on the downloaded update. Returns only when it cannot.
pub fn restart_to_update() {
    if fake() {
        set(State::Failed("A fake update cannot be applied.".into()));
        return;
    }
    let Some(manager) = manager() else { return };
    let Some(asset) = manager.get_update_pending_restart() else { return };
    match manager.wait_exit_then_apply_updates(&asset, false, true, Vec::<String>::new()) {
        Ok(()) => std::process::exit(0),
        Err(e) => set(State::Failed(e.to_string())),
    }
}

/// Runs `work` off the UI thread and redraws the windows while it runs (its progress shows in
/// the title bar and in Settings).
pub fn run_in_background(cx: &mut App, work: impl FnOnce() + Send + 'static) {
    cx.spawn(async move |cx| {
        let task = cx.background_executor().spawn(async move { work() });
        redraw_while_busy(cx).await;
        task.await;
        cx.update(|cx| cx.refresh_windows());
    })
    .detach();
}

async fn redraw_while_busy(cx: &mut gpui_kit::AsyncApp) {
    cx.background_executor().timer(Duration::from_millis(50)).await;
    while busy() {
        cx.update(|cx| cx.refresh_windows());
        cx.background_executor().timer(Duration::from_millis(200)).await;
    }
}

/// Starts the background checks; each downloads what it finds when Settings › About allows it.
pub fn spawn_checks(cx: &mut App) {
    if !fake() && manager().is_none() {
        set(State::NotInstalled);
        return;
    }
    cx.spawn(async move |cx| {
        let mut wait = if fake() { Duration::from_secs(3) } else { FIRST_CHECK };
        loop {
            cx.background_executor().timer(wait).await;
            wait = CHECK_EVERY;
            // Nothing more to look for once an update waits for the restart.
            if matches!(state(), State::Ready(_)) {
                continue;
            }
            let download = cx.update(|cx| crate::prefs::get(cx).auto_update);
            let task = cx.background_executor().spawn(async move { check(download) });
            redraw_while_busy(cx).await;
            task.await;
            cx.update(|cx| cx.refresh_windows());
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::deltas_are_smaller;

    const MB: u64 = 1024 * 1024;

    #[test]
    fn deltas_only_while_they_are_less_than_the_full_package() {
        let full = 16 * MB;
        assert!(deltas_are_smaller(&[4 * MB], full));
        assert!(deltas_are_smaller(&[4 * MB, 5 * MB, 6 * MB], full));
        assert!(!deltas_are_smaller(&[4 * MB, 5 * MB, 6 * MB, 2 * MB], full), "more than the full package");
        assert!(!deltas_are_smaller(&[16 * MB], full), "as much: the full one, nothing to patch");
        assert!(!deltas_are_smaller(&[], full), "no deltas");
        assert!(!deltas_are_smaller(&[u64::MAX, 1], u64::MAX), "no overflow");
    }
}

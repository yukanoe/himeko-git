// No console window next to the app in release builds on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod appearance;
mod assets;
mod avatars;
mod backdrop;
mod chrome;
mod commit_list;
mod details_pane;
mod diff_view;
mod git_settings;
mod graph_paint;
mod merge_banner;
mod prefs;
mod repo_list;
mod repo_watch;
mod settings;
mod settings_window;
mod sidebar;
mod style;
mod updater;
mod visible_text;
mod workspace;

fn main() {
    // Started by git or ssh to ask for a password: ask the running app, print the answer, exit.
    if let Some(code) = himeko_core::askpass::client_main() {
        std::process::exit(code);
    }
    // Installed by the release's installer: Velopack's hooks run here and exit, and a downloaded
    // update is applied. A copy that wasn't installed that way goes on as usual.
    updater::startup();
    // `himeko-git <folder>` opens that repository.
    let initial = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    let app = gpui_kit::application().with_assets(assets::AppAssets);
    // On macOS the app stays in the Dock when its last window is closed: clicking the Dock icon
    // (or opening the app again) brings back a main window instead of doing nothing.
    app.on_reopen(|cx| {
        if cx.windows().is_empty() {
            workspace::open_main_window(None, cx);
        }
    });
    app.run(move |cx| {
        gpui_kit::init(cx);
        git_settings::init();
        chrome::init();
        prefs::init(cx);
        avatars::init(cx);
        backdrop::init(cx);
        workspace::keys::bind(cx);
        workspace::open_main_window(initial, cx);
        updater::spawn_checks(cx);
    });
}

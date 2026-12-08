//! The window's frame: our own title bar (holding the toolbar) everywhere, and, with the
//! Translucent material, the desktop showing through the title bar, the repository list, the
//! sidebar and the status bar, with the main area as a card on top. On macOS the material is the
//! system's blur behind the window (as in Finder's sidebar); on Windows 11 (build 22621 and later)
//! it is Mica.

use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{App, Hsla, WindowBackgroundAppearance};

use crate::appearance::WindowMaterial;

static SUPPORTED: AtomicBool = AtomicBool::new(false);

/// Decides once, before a window opens, whether this system can show the desktop through it.
pub fn init() {
    SUPPORTED.store(material_available(), Ordering::Relaxed);
}

/// Whether the Translucent material can be shown here at all.
pub fn translucency_supported() -> bool {
    SUPPORTED.load(Ordering::Relaxed)
}

/// The windows show the desktop through their frame: chosen, and supported.
pub fn see_through(cx: &App) -> bool {
    translucency_supported() && crate::prefs::get(cx).window_material == WindowMaterial::Translucent
}

/// What a window is opened with, and set to when the material changes.
pub fn background(cx: &App) -> WindowBackgroundAppearance {
    if !see_through(cx) {
        WindowBackgroundAppearance::Opaque
    } else if cfg!(windows) {
        WindowBackgroundAppearance::MicaBackdrop
    } else {
        WindowBackgroundAppearance::Blurred
    }
}

/// What names the app to Linux desktops, for every window: Wayland matches it to the app's
/// `.desktop` file (and its icon), X11 sets it as the window class.
pub const APP_ID: &str = "HimekoGit";

/// The window icon X11 shows (Wayland takes it from the `.desktop` file instead). Elsewhere the
/// system takes it from the app: the exe's icon on Windows, the bundle's on macOS.
#[cfg(target_os = "linux")]
pub fn window_icon() -> Option<std::sync::Arc<image::RgbaImage>> {
    static ICON: std::sync::OnceLock<Option<std::sync::Arc<image::RgbaImage>>> = std::sync::OnceLock::new();
    ICON.get_or_init(|| {
        let full =
            image::load_from_memory_with_format(include_bytes!("../../../macos/AppIcon.png"), image::ImageFormat::Png)
                .ok()?
                .into_rgba8();
        // 128 px: sharp in task switchers, small enough for the X11 property.
        Some(std::sync::Arc::new(image::imageops::resize(&full, 128, 128, image::imageops::FilterType::Lanczos3)))
    })
    .clone()
}

#[cfg(not(target_os = "linux"))]
pub fn window_icon() -> Option<std::sync::Arc<image::RgbaImage>> {
    None
}

/// The frame's colour: over the material, the theme's background as strong as the surface wash
/// asks (so the app's light or dark choice holds whatever the system's is); else the sidebar's.
pub fn frame(cx: &App) -> Hsla {
    if see_through(cx) { cx.theme().background.opacity(wash(cx)) } else { cx.theme().sidebar }
}

/// How strongly the app's surfaces cover the material, 0 to 1.
pub fn wash(cx: &App) -> f32 {
    crate::prefs::get(cx).surface_wash as f32 / 100.
}

/// Puts the chosen material on every open window.
pub fn apply_material(cx: &mut App) {
    let background = background(cx);
    for window in cx.windows() {
        let _ = window.update(cx, |_, window, _| window.set_background_appearance(background));
    }
}

/// macOS always has the blur. GPUI applies Mica only from Windows 11 22H2 (build 22621) on;
/// older builds would show a black window instead. Elsewhere the blur depends on the compositor,
/// so it is not offered. `HIMEKO_NO_MICA` turns it off.
fn material_available() -> bool {
    if std::env::var_os("HIMEKO_NO_MICA").is_some() {
        return false;
    }
    cfg!(target_os = "macos") || windows_build().is_some_and(|build| build >= 22621)
}

#[cfg(windows)]
fn windows_build() -> Option<u32> {
    let key = windows_registry::LOCAL_MACHINE.open(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion").ok()?;
    key.get_string("CurrentBuildNumber").ok()?.trim().parse().ok()
}

#[cfg(not(windows))]
fn windows_build() -> Option<u32> {
    None
}

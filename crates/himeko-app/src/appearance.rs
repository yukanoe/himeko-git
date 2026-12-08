//! How the app looks: light or dark (or following the OS), the tone of the dark theme, the accent
//! colour and the scroll bars. Each is a choice remembered between runs; [`apply`] puts them all
//! on GPUI Kit's theme.

use gpui_kit::component::scroll::ScrollbarMode;
use gpui_kit::component::{Theme, ThemeColor, ThemeMode};
use gpui_kit::{App, Hsla, WindowAppearance};

use crate::prefs::Prefs;

/// The interface font where the OS has a better one than GPUI's default: Windows 11's variable
/// Segoe UI (Windows 10 falls back to the default).
const UI_FONT: Option<&str> = if cfg!(windows) { Some("Segoe UI Variable Text") } else { None };

/// A choice among a few named values, saved under `$setting` as its label in lower case.
macro_rules! choice {
    ($(#[$doc:meta])* $name:ident, $setting:literal, [$first:ident => $first_label:literal $(, $variant:ident => $label:literal)* $(,)?]) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
        pub enum $name {
            #[default]
            $first,
            $($variant,)*
        }

        impl $name {
            pub const ALL: &[$name] = &[$name::$first $(, $name::$variant)*];

            pub fn label(self) -> &'static str {
                match self {
                    $name::$first => $first_label,
                    $($name::$variant => $label,)*
                }
            }

            /// The saved choice; the first one when nothing (readable) was saved.
            pub fn load() -> Self {
                let saved = crate::settings::get($setting).into_iter().next().unwrap_or_default();
                Self::ALL.iter().copied().find(|c| c.key() == saved).unwrap_or_default()
            }

            pub fn save(self) {
                crate::settings::set($setting, &[self.key()]);
            }

            fn key(self) -> String {
                self.label().to_ascii_lowercase().replace(' ', "-")
            }
        }
    };
}

choice!(
    /// Light or dark, or following the OS.
    Appearance, "appearance", [System => "System", Light => "Light", Dark => "Dark"]
);

choice!(
    /// The tone of the dark theme's surfaces: GPUI Kit's near black, or a lighter grey, tinted or
    /// not.
    DarkStyle, "dark_style", [Graphite => "Graphite", Black => "Black", Slate => "Slate", Ocean => "Ocean"]
);

choice!(
    /// The colour of primary buttons, switches, the selection and focus rings.
    Accent, "accent", [
        Blue => "Blue", Purple => "Purple", Pink => "Pink", Red => "Red", Orange => "Orange",
        Yellow => "Yellow", Green => "Green", Teal => "Teal", Graphite => "Graphite", Mono => "Mono",
    ]
);

choice!(
    /// When scroll bars show.
    ScrollBars, "scroll_bars", [WhenScrolling => "When scrolling", OnHover => "On hover", Always => "Always"]
);

choice!(
    /// What is behind the window: the desktop, blurred, or nothing.
    WindowMaterial, "window_material", [Translucent => "Translucent", Solid => "Solid"]
);

impl DarkStyle {
    /// Hue, saturation, and the lightness the darkest surface is lifted to; `None` for GPUI Kit's
    /// own colours.
    fn tone(self) -> Option<(f32, f32, f32)> {
        match self {
            DarkStyle::Black => None,
            DarkStyle::Graphite => Some((0., 0., 0.11)),
            // A cool blue-grey.
            DarkStyle::Slate => Some((220. / 360., 0.12, 0.14)),
            DarkStyle::Ocean => Some((215. / 360., 0.28, 0.12)),
        }
    }

    /// A sample of the background, for the settings' swatch.
    pub fn sample(self) -> Hsla {
        match self.tone() {
            Some((h, s, l)) => gpui_kit::hsla(h, s, l, 1.),
            None => gpui_kit::hsla(0., 0., 0.04, 1.),
        }
    }
}

impl Accent {
    /// The colour, `None` for the theme's own (white in dark, black in light).
    pub fn color(self) -> Option<Hsla> {
        let hex = match self {
            Accent::Mono => return None,
            Accent::Blue => 0x0a84ff,
            Accent::Purple => 0xa45ee5,
            Accent::Pink => 0xe8457c,
            Accent::Red => 0xe5484d,
            Accent::Orange => 0xf0882a,
            Accent::Yellow => 0xe5b400,
            Accent::Green => 0x30a46c,
            Accent::Teal => 0x12a5a5,
            Accent::Graphite => 0x8e8e93,
        };
        Some(gpui_kit::rgb(hex).into())
    }
}

/// Puts every appearance choice on the theme and redraws the windows. `System` reads the OS's
/// current appearance, so this is also what runs when the OS switches.
pub fn apply(p: &Prefs, cx: &mut App) {
    let mode = match p.appearance {
        Appearance::System => match cx.window_appearance() {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => ThemeMode::Dark,
            WindowAppearance::Light | WindowAppearance::VibrantLight => ThemeMode::Light,
        },
        Appearance::Light => ThemeMode::Light,
        Appearance::Dark => ThemeMode::Dark,
    };
    // Loads the mode's own colours; the edits below go over them.
    Theme::change(mode, None, cx);
    let (style, accent, scroll_bars) = (p.dark_style, p.accent, p.scroll_bars);
    Theme::update(cx, |theme| {
        if let Some(font) = UI_FONT {
            theme.font_family = font.into();
        }
        if mode.is_dark()
            && let Some(tone) = style.tone()
        {
            theme.colors = toned(&theme.colors, tone);
        }
        if let Some(color) = accent.color() {
            accented(&mut theme.colors, color);
        }
        theme.scrollbar_mode = match scroll_bars {
            ScrollBars::WhenScrolling => ScrollbarMode::Scrolling,
            ScrollBars::OnHover => ScrollbarMode::Hover,
            ScrollBars::Always => ScrollbarMode::Always,
        };
    });
}

/// `colors` with every grey moved to the tone: dark greys lifted so the darkest is at the tone's
/// lightness, and all of them given its hue. Coloured ones (selection, danger…) stay.
fn toned(colors: &ThemeColor, (hue, saturation, lift): (f32, f32, f32)) -> ThemeColor {
    // Every field, whatever their number: through their serialized form.
    let Ok(serde_json::Value::Object(mut fields)) = serde_json::to_value(colors) else { return *colors };
    for value in fields.values_mut() {
        if let Ok(color) = serde_json::from_value::<Hsla>(value.clone())
            && let Ok(new) = serde_json::to_value(tone(color, hue, saturation, lift))
        {
            *value = new;
        }
    }
    serde_json::from_value(serde_json::Value::Object(fields)).unwrap_or(*colors)
}

fn tone(c: Hsla, hue: f32, saturation: f32, lift: f32) -> Hsla {
    if c.s > 0.15 {
        return c;
    }
    // Lightness up to a half moves from [0, 0.5] to [lift, 0.5]; lighter greys (text) only take
    // the hue, half as strongly.
    let (l, s) = if c.l < 0.5 { (lift + c.l * (0.5 - lift) / 0.5, saturation) } else { (c.l, saturation * 0.5) };
    Hsla { h: hue, s, l, a: c.a }
}

/// Puts `accent` on what the theme draws in its primary colour.
fn accented(c: &mut ThemeColor, accent: Hsla) {
    // Dark text on a light accent (yellow), white on the others.
    let on_accent: Hsla = if accent.l > 0.6 { gpui_kit::black() } else { gpui_kit::white() };
    let hover = Hsla { l: (accent.l + 0.06).min(1.), ..accent };
    let active = Hsla { l: (accent.l - 0.06).max(0.), ..accent };
    c.primary = accent;
    c.primary_hover = hover;
    c.primary_active = active;
    c.primary_foreground = on_accent;
    c.button_primary = accent;
    c.button_primary_hover = hover;
    c.button_primary_active = active;
    c.button_primary_foreground = on_accent;
    c.ring = accent;
    c.caret = accent;
    // Not `switch`: that is the track of a switch turned off; on, it takes `primary`.
    c.slider_bar = accent;
    c.slider_thumb = gpui_kit::white();
    c.progress_bar = accent;
    c.link = accent;
    c.link_hover = hover;
    c.link_active = active;
    c.drag_border = accent;
    c.selection = accent.opacity(0.45);
    c.list_active = accent.opacity(0.22);
    c.list_active_border = accent;
    c.table_active = accent.opacity(0.22);
    c.table_active_border = accent;
    c.sidebar_primary = accent;
    c.sidebar_primary_foreground = on_accent;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toning_lifts_greys_and_keeps_colours() {
        let black = gpui_kit::hsla(0., 0., 0.04, 1.);
        let lifted = tone(black, 0.6, 0.1, 0.12);
        assert!(lifted.l > 0.12 && lifted.l < 0.2 && lifted.h == 0.6);
        let blue: Hsla = gpui_kit::rgb(0x1d4ed8).into();
        assert_eq!(tone(blue, 0.6, 0.1, 0.12), blue);
        // Text stays light.
        let text = tone(gpui_kit::hsla(0., 0., 0.98, 1.), 0.6, 0.1, 0.12);
        assert!((text.l - 0.98).abs() < 1e-6);
    }

    #[test]
    fn choices_round_trip_through_their_keys() {
        for &s in ScrollBars::ALL {
            assert_eq!(ScrollBars::ALL.iter().find(|c| c.key() == s.key()), Some(&s));
        }
        assert_eq!(ScrollBars::WhenScrolling.key(), "when-scrolling");
        assert_eq!(Appearance::Dark.key(), "dark");
    }
}

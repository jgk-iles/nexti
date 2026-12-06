//! Design tokens for the desktop app ("Quiet focus").
//!
//! One indigo accent on neutral surfaces that step lighter for depth instead
//! of using shadows. Dark and light are equals; the app follows the system
//! appearance unless `NEXTI_THEME` is set to `dark` or `light`. The card
//! webview gets the same palette as CSS variables (see `css_vars`).
//!
//! Fonts are bundled so the app looks the same on every OS and never loads
//! anything from the network: Inter for the UI, JetBrains Mono for key hints,
//! Source Serif 4 for card text (served to the webview).

// Some tokens are only used once every screen has been restyled.
#![allow(dead_code)]

use std::borrow::Cow;

use gpui::{App, Rgba, WindowAppearance, rgb};

pub const UI_FONT: &str = "Inter";
pub const MONO_FONT: &str = "JetBrains Mono";

/// Corner radii: controls, rows and buttons, panels and cards.
pub const RADIUS_SM: f32 = 6.;
pub const RADIUS_MD: f32 = 10.;
pub const RADIUS_LG: f32 = 14.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Dark,
    Light,
}

/// The app's colour tokens. Names describe roles, not hues.
#[derive(Clone, Debug)]
pub struct Theme {
    pub mode: Mode,
    /// Window background.
    pub base: Rgba,
    /// Sidebar, a step darker (dark) or greyer (light) than `base`.
    pub sidebar: Rgba,
    /// Panels and the card.
    pub surface: Rgba,
    /// Hovered or selected rows, key hints, secondary buttons.
    pub raised: Rgba,
    /// Borders and dividers.
    pub line: Rgba,
    pub text: Rgba,
    /// Secondary text.
    pub muted: Rgba,
    /// Tertiary text and hints.
    pub subtle: Rgba,
    /// Zero counts and disabled text.
    pub faint: Rgba,
    pub accent: Rgba,
    /// Text on an accent fill.
    pub on_accent: Rgba,
    /// Accent-tinted fill for badges and highlights.
    pub accent_soft: Rgba,
    pub new: Rgba,
    pub learning: Rgba,
    pub due: Rgba,
    pub again: Rgba,
    pub hard: Rgba,
    pub good: Rgba,
    pub easy: Rgba,
    /// Fill for added content in a proposal diff.
    pub added_bg: Rgba,
}

fn rgba(hex: u32, alpha: f32) -> Rgba {
    let mut c = rgb(hex);
    c.a = alpha;
    c
}

impl Theme {
    pub fn dark() -> Self {
        Self {
            mode: Mode::Dark,
            base: rgb(0x0F1115),
            sidebar: rgb(0x0B0D10),
            surface: rgb(0x171A21),
            raised: rgb(0x1F232C),
            line: rgb(0x2A2F3A),
            text: rgb(0xECEEF2),
            muted: rgb(0xA3AAB8),
            subtle: rgb(0x7C8494),
            faint: rgb(0x4A505C),
            accent: rgb(0x8B97FF),
            on_accent: rgb(0x0F1115),
            accent_soft: rgba(0x8B97FF, 0.14),
            new: rgb(0x7DB8FF),
            learning: rgb(0xF4B06C),
            due: rgb(0x6ACF95),
            again: rgb(0xF27C7C),
            hard: rgb(0xF4B06C),
            good: rgb(0x6ACF95),
            easy: rgb(0x7DB8FF),
            added_bg: rgba(0x5CC48A, 0.08),
        }
    }

    pub fn light() -> Self {
        Self {
            mode: Mode::Light,
            base: rgb(0xF6F6F4),
            sidebar: rgb(0xEFEFEC),
            surface: rgb(0xFFFFFF),
            raised: rgb(0xEEEEEB),
            line: rgb(0xE2E2DE),
            text: rgb(0x17181C),
            muted: rgb(0x5A606C),
            subtle: rgb(0x6B7180),
            faint: rgb(0xB5B8BE),
            accent: rgb(0x4C57D6),
            on_accent: rgb(0xFFFFFF),
            accent_soft: rgba(0x4C57D6, 0.10),
            new: rgb(0x2F6FD0),
            learning: rgb(0xB8650F),
            due: rgb(0x1E8A50),
            again: rgb(0xC93C3C),
            hard: rgb(0xB8650F),
            good: rgb(0x1E8A50),
            easy: rgb(0x2F6FD0),
            added_bg: rgba(0x1E8A50, 0.08),
        }
    }

    pub fn for_mode(mode: Mode) -> Self {
        match mode {
            Mode::Dark => Self::dark(),
            Mode::Light => Self::light(),
        }
    }

    pub fn is_dark(&self) -> bool {
        self.mode == Mode::Dark
    }

    /// CSS custom properties for the card webview, so default card styling
    /// and the area around imported cards match the app.
    pub fn css_vars(&self) -> String {
        let vars = [
            ("base", self.base),
            ("surface", self.surface),
            ("raised", self.raised),
            ("line", self.line),
            ("text", self.text),
            ("muted", self.muted),
            ("accent", self.accent),
            ("accent-soft", self.accent_soft),
        ];
        let mut css = String::from(":root{");
        for (name, c) in vars {
            css.push_str(&format!("--nx-{name}:{};", css_color(c)));
        }
        css.push('}');
        css
    }
}

fn css_color(c: Rgba) -> String {
    let b = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    format!("rgba({},{},{},{:.2})", b(c.r), b(c.g), b(c.b), c.a)
}

/// Which theme to use: `NEXTI_THEME=dark|light` wins, otherwise follow the
/// system. Anything else (or `system`) means follow the system.
pub fn mode_for(appearance: WindowAppearance) -> Mode {
    match std::env::var("NEXTI_THEME").as_deref() {
        Ok("dark") => Mode::Dark,
        Ok("light") => Mode::Light,
        _ => match appearance {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Mode::Dark,
            WindowAppearance::Light | WindowAppearance::VibrantLight => Mode::Light,
        },
    }
}

/// Register the bundled UI fonts with GPUI.
pub fn load_fonts(cx: &mut App) {
    let fonts: Vec<Cow<'static, [u8]>> = vec![
        Cow::Borrowed(include_bytes!("../assets/fonts/inter/Inter-Regular.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/inter/Inter-Medium.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/inter/Inter-SemiBold.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/inter/Inter-Bold.ttf")),
        Cow::Borrowed(include_bytes!(
            "../assets/fonts/jetbrains-mono/JetBrainsMono-Medium.ttf"
        )),
    ];
    if let Err(e) = cx.text_system().add_fonts(fonts) {
        eprintln!("nexti: could not load bundled fonts, using system fonts: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn css_vars_cover_both_themes() {
        for t in [Theme::dark(), Theme::light()] {
            let css = t.css_vars();
            assert!(css.starts_with(":root{--nx-base:rgba("));
            assert!(css.contains("--nx-accent-soft:"));
        }
        assert!(Theme::dark().css_vars().contains("rgba(15,17,21,1.00)"));
    }
}

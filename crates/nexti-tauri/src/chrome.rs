//! Window chrome that feels at home on each desktop: the sidebar and title
//! bar take the look of the platform the app runs on, while the screens keep
//! Nexti's own "Quiet focus" design.
//!
//! - **macOS**: an overlay title bar with the traffic lights inline in the
//!   sidebar, which sits on the system's sidebar vibrancy material.
//! - **Windows 11**: Mica behind the sidebar and title bar, with the content
//!   on a raised layer and Windows-style caption buttons.
//! - **GNOME**: a libadwaita-style split view: one header bar across sidebar
//!   and content, window buttons where the desktop's button layout puts them,
//!   GTK's own client-side shadow and resize borders.
//! - **KDE Plasma**: KWin's own title bar (server-side, so it is Breeze or
//!   whatever theme the user picked), Breeze-like sidebar colours read from
//!   the user's colour scheme, and a translucent blurred sidebar when KWin
//!   offers blur.
//!
//! On Linux the colour scheme and accent come from the XDG settings portal,
//! and follow it live. The window is built here, not in `tauri.conf.json`,
//! because the options depend on the desktop found at run time.
//! `NEXTI_CHROME` (gnome, kde, macos, windows, plain) forces a style and
//! `NEXTI_SIDEBAR` (blur, solid) the sidebar material, for trying them out.

use std::sync::Mutex;

use serde::Serialize;
use tauri::{App, Manager, State, WebviewUrl, WebviewWindowBuilder};

#[cfg(target_os = "linux")]
mod linux;

/// Which platform's look the chrome takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Style {
    Gnome,
    Kde,
    Macos,
    Windows,
    /// Other desktops: the app's own sidebar under the system title bar.
    Plain,
}

impl Style {
    fn parse(s: &str) -> Option<Self> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "gnome" | "adwaita" | "libadwaita" => Style::Gnome,
            "kde" | "plasma" | "breeze" => Style::Kde,
            "macos" | "mac" => Style::Macos,
            "windows" | "win" => Style::Windows,
            "plain" | "none" => Style::Plain,
            _ => return None,
        })
    }

    /// The style for this machine: `NEXTI_CHROME` if set, else the OS and,
    /// on Linux, the desktop named in `XDG_CURRENT_DESKTOP`.
    pub fn detect() -> Self {
        if let Some(style) = std::env::var("NEXTI_CHROME")
            .ok()
            .and_then(|s| Style::parse(&s))
        {
            return style;
        }
        if cfg!(target_os = "macos") {
            Style::Macos
        } else if cfg!(windows) {
            Style::Windows
        } else {
            let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
            let session = std::env::var("DESKTOP_SESSION").unwrap_or_default();
            Style::from_desktop(&desktop, &session)
        }
    }

    /// `XDG_CURRENT_DESKTOP` is a colon-separated list, most specific first
    /// (Ubuntu sets `ubuntu:GNOME`, Plasma sets `KDE`).
    fn from_desktop(desktop: &str, session: &str) -> Self {
        let names = desktop
            .split(':')
            .chain(std::iter::once(session))
            .map(str::to_ascii_lowercase);
        for name in names {
            match name.as_str() {
                "gnome" | "gnome-classic" | "gnome-flashback" | "ubuntu" | "pop" | "unity"
                | "budgie" | "budgie:gnome" | "zorin" => return Style::Gnome,
                "kde" | "plasma" | "plasmawayland" | "plasmax11" => return Style::Kde,
                _ => {}
            }
        }
        Style::Plain
    }

    /// Whether the sidebar is translucent by default. GNOME's own apps keep
    /// a solid sidebar, so Nexti does too there.
    fn blur_by_default(self) -> bool {
        matches!(self, Style::Kde | Style::Macos | Style::Windows)
    }
}

/// What the page needs to draw the chrome. Sent by the `chrome` command and
/// again as a `chrome` event when the desktop's settings change.
#[derive(Clone, Debug, Serialize)]
pub struct Chrome {
    pub style: Style,
    /// What shows through the sidebar: `solid`, `blur` (KWin), `vibrancy`
    /// (macOS) or `mica` (Windows). The page paints the sidebar opaque for
    /// `solid` and translucent otherwise.
    pub material: &'static str,
    /// Whether the page draws its own title bar (and so its drag area).
    pub title_bar: bool,
    /// Window buttons the page draws, left and right of the title bar, in
    /// order: `close`, `minimize`, `maximize`. Empty when the system draws
    /// them (KDE, macOS, other desktops).
    pub buttons_left: Vec<String>,
    pub buttons_right: Vec<String>,
    /// `dark` or `light` from the desktop, or null to leave it to
    /// `prefers-color-scheme` (and `NEXTI_THEME`, which wins over both).
    pub scheme: Option<&'static str>,
    /// The desktop's accent colour as `#rrggbb`, or null to keep Nexti's.
    pub accent: Option<String>,
    /// KDE colour scheme roles (`window`, `view`, `header`, `text`, `muted`,
    /// `line`) as `#rrggbb`, so the sidebar matches the user's scheme.
    pub palette: Option<Palette>,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub struct Palette {
    pub window: Option<String>,
    pub view: Option<String>,
    pub header: Option<String>,
    pub text: Option<String>,
    pub muted: Option<String>,
    pub selection: Option<String>,
}

pub struct ChromeState(pub Mutex<Chrome>);

#[tauri::command]
pub fn chrome(state: State<ChromeState>) -> Chrome {
    state.0.lock().unwrap().clone()
}

/// The sidebar's width in CSS pixels; the blur region on Linux covers it.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub const SIDEBAR_WIDTH: i32 = 232;

fn want_blur(style: Style) -> bool {
    match std::env::var("NEXTI_SIDEBAR").as_deref() {
        Ok("blur") => true,
        Ok("solid") => false,
        _ => style.blur_by_default() && !transparency_breaks(),
    }
}

/// WebKitGTK drops the first frame of a transparent window on NVIDIA's
/// proprietary driver (seen on Plasma 6.8, WebKitGTK 2.54, Wayland and X11
/// alike) and only repaints what changes, so the page shows blank. A forced
/// repaint (below) wasn't enough there, so the window stays opaque on NVIDIA
/// unless `NEXTI_SIDEBAR=blur` asks otherwise.
fn transparency_breaks() -> bool {
    cfg!(target_os = "linux") && std::path::Path::new("/proc/driver/nvidia/version").exists()
}

/// Repaints the whole page once. In a transparent window on NVIDIA's
/// proprietary driver (seen on Plasma 6.8, WebKitGTK 2.54, Wayland and X11
/// alike) WebKitGTK drops its first full frame and only repaints what
/// changes, so the window stays blank until it is resized. The page calls
/// this after its first render and whenever the sidebar material changes;
/// it grows the window by a pixel and back, which makes WebKit paint
/// everything. Elsewhere it does nothing.
#[tauri::command]
pub async fn chrome_repaint(window: tauri::WebviewWindow) {
    if !cfg!(target_os = "linux") || window.is_maximized().unwrap_or(false) {
        return;
    }
    let Ok(size) = window.inner_size() else {
        return;
    };
    let nudged = tauri::PhysicalSize::new(size.width + 1, size.height);
    if window.set_size(nudged).is_ok() {
        std::thread::sleep(std::time::Duration::from_millis(50));
        let _ = window.set_size(size);
    }
}

/// Builds the main window for this desktop and registers the chrome state.
pub fn build_main_window(app: &mut App) -> tauri::Result<()> {
    let style = Style::detect();
    let blur = want_blur(style);
    let builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
        .title("Nexti")
        .inner_size(1180.0, 780.0)
        .min_inner_size(720.0, 520.0);
    let (builder, chrome) = configure(builder, style, blur);
    let window = builder.build()?;

    #[cfg(target_os = "linux")]
    let chrome = {
        let mut chrome = chrome;
        linux::after_build(&window, &mut chrome, blur);
        chrome
    };
    #[cfg(not(target_os = "linux"))]
    let _ = &window;

    app.manage(ChromeState(Mutex::new(chrome)));
    #[cfg(target_os = "linux")]
    linux::watch(app.handle().clone());
    Ok(())
}

fn base_chrome(style: Style) -> Chrome {
    Chrome {
        style,
        material: "solid",
        title_bar: false,
        buttons_left: Vec::new(),
        buttons_right: Vec::new(),
        scheme: None,
        accent: None,
        palette: None,
    }
}

type Builder<'a> = WebviewWindowBuilder<'a, tauri::Wry, App>;

fn configure(builder: Builder<'_>, style: Style, blur: bool) -> (Builder<'_>, Chrome) {
    let mut chrome = base_chrome(style);
    #[cfg(target_os = "macos")]
    if style == Style::Macos {
        return (macos(builder, blur, &mut chrome), chrome);
    }
    #[cfg(windows)]
    if style == Style::Windows {
        return (windows(builder, blur, &mut chrome), chrome);
    }
    #[cfg(target_os = "linux")]
    match style {
        // GTK keeps its decorations (shadow, rounded corners, resize
        // borders); `linux::after_build` swaps its title bar for an empty
        // one so the page's header bar takes its place. The window is
        // transparent so the page can round its corners to match.
        Style::Gnome => {
            chrome.title_bar = true;
            return (builder.transparent(!transparency_breaks()), chrome);
        }
        // KWin draws the title bar; the window is see-through only where
        // the page leaves the sidebar translucent.
        Style::Kde if blur => return (builder.transparent(true), chrome),
        _ => {}
    }
    let builder = match style {
        // A style this OS can't do natively (say, macOS chrome on Linux,
        // for screenshots): the page draws all of it.
        Style::Macos | Style::Windows | Style::Gnome => {
            chrome.title_bar = true;
            chrome.buttons_right = match style {
                Style::Windows => vec!["minimize".into(), "maximize".into(), "close".into()],
                Style::Gnome => vec!["close".into()],
                _ => Vec::new(),
            };
            builder.decorations(false)
        }
        Style::Kde | Style::Plain => opaque(builder),
    };
    let _ = blur;
    (builder, chrome)
}

/// Opaque windows start in Quiet focus dark, so there is no white flash.
fn opaque(builder: Builder<'_>) -> Builder<'_> {
    builder.background_color(tauri::window::Color(0x0F, 0x11, 0x15, 0xFF))
}

/// An overlay title bar with the traffic lights inline in the sidebar, over
/// the system's sidebar material (the same `NSVisualEffectView` Finder and
/// Claude use).
#[cfg(target_os = "macos")]
fn macos<'a>(builder: Builder<'a>, blur: bool, chrome: &mut Chrome) -> Builder<'a> {
    use tauri::window::{Effect, EffectState, EffectsBuilder};
    chrome.title_bar = true;
    let builder = builder
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true)
        .traffic_light_position(tauri::LogicalPosition::new(18.0, 24.0));
    if !blur {
        return opaque(builder);
    }
    chrome.material = "vibrancy";
    builder.transparent(true).effects(
        EffectsBuilder::new()
            .effect(Effect::Sidebar)
            .state(EffectState::FollowsWindowActiveState)
            .build(),
    )
}

/// No system title bar: the page draws Windows 11 caption buttons, and Mica
/// shows through the sidebar and title bar. DWM keeps the shadow and the
/// rounded corners.
#[cfg(windows)]
fn windows<'a>(builder: Builder<'a>, blur: bool, chrome: &mut Chrome) -> Builder<'a> {
    use tauri::window::{Effect, EffectsBuilder};
    chrome.title_bar = true;
    chrome.buttons_right = vec!["minimize".into(), "maximize".into(), "close".into()];
    let builder = builder.decorations(false).shadow(true);
    if !blur {
        return opaque(builder);
    }
    chrome.material = "mica";
    builder
        .transparent(true)
        .effects(EffectsBuilder::new().effect(Effect::Mica).build())
}

/// Parses a GTK/GNOME button layout such as `appmenu:minimize,close` into
/// the buttons left and right of the title, keeping only the three window
/// buttons the page draws.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn parse_button_layout(layout: &str) -> (Vec<String>, Vec<String>) {
    let side = |s: &str| -> Vec<String> {
        s.split(',')
            .map(str::trim)
            .filter(|b| matches!(*b, "close" | "minimize" | "maximize"))
            .map(String::from)
            .collect()
    };
    match layout.split_once(':') {
        Some((left, right)) => (side(left), side(right)),
        None => (side(layout), Vec::new()),
    }
}

/// Formats a colour as `#rrggbb`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn hex(r: u8, g: u8, b: u8) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktops_map_to_styles() {
        assert_eq!(Style::from_desktop("GNOME", ""), Style::Gnome);
        assert_eq!(Style::from_desktop("ubuntu:GNOME", ""), Style::Gnome);
        assert_eq!(Style::from_desktop("KDE", "plasma"), Style::Kde);
        assert_eq!(Style::from_desktop("", "plasmawayland"), Style::Kde);
        assert_eq!(Style::from_desktop("Hyprland", "hyprland"), Style::Plain);
        assert_eq!(Style::from_desktop("", ""), Style::Plain);
    }

    #[test]
    fn styles_parse_from_env_names() {
        assert_eq!(Style::parse("Breeze"), Some(Style::Kde));
        assert_eq!(Style::parse("libadwaita"), Some(Style::Gnome));
        assert_eq!(Style::parse("mac"), Some(Style::Macos));
        assert_eq!(Style::parse("nope"), None);
    }

    #[test]
    fn button_layouts_keep_window_buttons_only() {
        let (l, r) = parse_button_layout("appmenu:minimize,maximize,close");
        assert!(l.is_empty());
        assert_eq!(r, ["minimize", "maximize", "close"]);
        let (l, r) = parse_button_layout("close,minimize:icon");
        assert_eq!(l, ["close", "minimize"]);
        assert!(r.is_empty());
        let (l, r) = parse_button_layout("appmenu:close");
        assert!(l.is_empty());
        assert_eq!(r, ["close"]);
    }

    #[test]
    fn colours_format_as_hex() {
        assert_eq!(hex(61, 174, 233), "#3daee9");
    }
}

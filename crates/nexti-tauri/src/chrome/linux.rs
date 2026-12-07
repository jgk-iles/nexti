//! Linux desktop integration: the XDG settings portal (colour scheme,
//! accent, button layout), KDE colour schemes, GTK's title bar on GNOME, and
//! sidebar blur on KWin.

use gtk::gio;
use gtk::glib::{self, Variant};
use gtk::prelude::*;
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};

use super::{Chrome, ChromeState, Palette, SIDEBAR_WIDTH, Style, hex, parse_button_layout};

mod blur;

/// Fills in what the desktop says and finishes the GTK window.
pub fn after_build(window: &WebviewWindow, chrome: &mut Chrome, blur: bool) {
    read_desktop(chrome);
    let Ok(gtk_window) = window.gtk_window() else {
        return;
    };
    if chrome.style == Style::Gnome {
        use_page_title_bar(&gtk_window);
    }
    if blur && chrome.style == Style::Kde {
        let app = window.app_handle().clone();
        let enable = move |w: &gtk::ApplicationWindow| {
            let Some(method) = blur::enable(w, SIDEBAR_WIDTH) else {
                return;
            };
            eprintln!("nexti: sidebar blur via {method}");
            // Repaint so the compositor sees a commit with the new state.
            w.queue_draw();
            let state = app.state::<ChromeState>();
            let chrome = {
                let mut c = state.0.lock().unwrap();
                c.material = "blur";
                c.clone()
            };
            let _ = app.emit("chrome", chrome);
        };
        if gtk_window.is_realized() {
            // Managed state is registered right after this returns; wait a
            // tick so `enable` can find it.
            let w = gtk_window.clone();
            glib::idle_add_local_once(move || enable(&w));
        } else {
            gtk_window.connect_realize(move |w| {
                let w = w.clone();
                let enable = enable.clone();
                glib::idle_add_local_once(move || enable(&w));
            });
        }
    }
}

/// Keeps GTK's client-side decorations (shadow, rounded corners, resize
/// borders, the desktop's double-click and right-click actions) but swaps
/// its title bar for an empty widget, so the page's own header bar spans the
/// sidebar and content the way a libadwaita window does.
fn use_page_title_bar(window: &gtk::ApplicationWindow) {
    let empty = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    empty.set_size_request(-1, 0);
    // Themes give a title bar a height, padding and background; this one
    // must take no room at all.
    let css = gtk::CssProvider::new();
    if css
        .load_from_data(b"* { min-height: 0; padding: 0; margin: 0; border: 0; background: none; box-shadow: none; }")
        .is_ok()
    {
        empty
            .style_context()
            .add_provider(&css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
    if window.is_realized() {
        // GTK only switches to client-side decorations before the window is
        // realized: hide and re-show it around the change.
        let visible = window.is_visible();
        window.hide();
        window.unrealize();
        window.set_titlebar(Some(&empty));
        if visible {
            window.show_all();
        }
    } else {
        window.set_titlebar(Some(&empty));
    }
    empty.show();
    // Round GTK's shadow and outline the way the page rounds its corners.
    let css = gtk::CssProvider::new();
    if css
        .load_from_data(b"decoration { border-radius: 12px; }")
        .is_ok()
    {
        window
            .style_context()
            .add_provider(&css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
}

/// Re-reads the desktop's settings whenever the portal says one changed
/// (dark mode, accent, button layout, KDE colour scheme) and sends the page
/// the new chrome.
pub fn watch(app: AppHandle) {
    let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else {
        return;
    };
    #[allow(deprecated)] // the replacement needs a newer GIO than CI has
    // The subscription lasts until unsubscribed, so for the app's life.
    let _ = bus.signal_subscribe(
        Some(PORTAL),
        Some(SETTINGS),
        Some("SettingChanged"),
        Some(PORTAL_PATH),
        None,
        gio::DBusSignalFlags::NONE,
        move |_, _, _, _, _, _| {
            let state = app.state::<ChromeState>();
            let chrome = {
                let mut c = state.0.lock().unwrap();
                read_desktop(&mut c);
                c.clone()
            };
            let _ = app.emit("chrome", chrome);
        },
    );
}

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const SETTINGS: &str = "org.freedesktop.portal.Settings";

fn read_desktop(chrome: &mut Chrome) {
    let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok();
    let read = |ns: &str, key: &str| bus.as_ref().and_then(|b| portal_read(b, ns, key));

    chrome.scheme = read("org.freedesktop.appearance", "color-scheme")
        .and_then(|v| v.get::<u32>())
        .and_then(|n| match n {
            1 => Some("dark"),
            2 => Some("light"),
            _ => None,
        });
    chrome.accent = read("org.freedesktop.appearance", "accent-color")
        .and_then(|v| v.get::<(f64, f64, f64)>())
        .filter(|(r, g, b)| [r, g, b].iter().all(|c| (0.0..=1.0).contains(*c)))
        .map(|(r, g, b)| hex(unit(r), unit(g), unit(b)));

    match chrome.style {
        Style::Gnome => {
            let layout = read("org.gnome.desktop.wm.preferences", "button-layout")
                .and_then(|v| v.str().map(String::from))
                .or_else(|| {
                    gtk::Settings::default().and_then(|s| s.gtk_decoration_layout().map(Into::into))
                })
                .unwrap_or_else(|| "appmenu:close".into());
            let (left, right) = parse_button_layout(&layout);
            chrome.buttons_left = left;
            chrome.buttons_right = right;
        }
        Style::Kde => {
            let palette = kde_palette();
            if chrome.accent.is_none() {
                chrome.accent = palette.as_ref().and_then(|p| p.selection.clone());
            }
            chrome.palette = palette;
        }
        _ => {}
    }
}

fn unit(c: f64) -> u8 {
    (c * 255.0).round() as u8
}

/// Reads one setting from the XDG settings portal. `ReadOne` (version 2)
/// returns the value in one variant; the older `Read` wraps it twice.
fn portal_read(bus: &gio::DBusConnection, namespace: &str, key: &str) -> Option<Variant> {
    let call = |method: &str| {
        bus.call_sync(
            Some(PORTAL),
            PORTAL_PATH,
            SETTINGS,
            method,
            Some(&(namespace, key).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            500,
            gio::Cancellable::NONE,
        )
        .ok()
    };
    let mut value = call("ReadOne").or_else(|| call("Read"))?.child_value(0);
    // Unwrap only real `v` boxes: asking GLib to unbox anything else logs a
    // critical warning.
    while value.type_() == glib::VariantTy::VARIANT {
        let Some(inner) = value.as_variant() else {
            break;
        };
        value = inner;
    }
    Some(value)
}

/// The user's KDE colour scheme, from `kdeglobals`.
fn kde_palette() -> Option<Palette> {
    let path = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join(".config")))?
        .join("kdeglobals");
    let text = std::fs::read_to_string(path).ok()?;
    let palette = parse_kdeglobals(&text);
    (palette != Palette::default()).then_some(palette)
}

/// Picks the colour roles the sidebar uses out of a `kdeglobals` file.
fn parse_kdeglobals(text: &str) -> Palette {
    let mut palette = Palette::default();
    let mut section = "";
    for line in text.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name;
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let slot = match (section, key.trim()) {
            ("Colors:Window", "BackgroundNormal") => &mut palette.window,
            ("Colors:View", "BackgroundNormal") => &mut palette.view,
            ("Colors:Header", "BackgroundNormal") => &mut palette.header,
            ("Colors:Window", "ForegroundNormal") => &mut palette.text,
            ("Colors:Window", "ForegroundInactive") => &mut palette.muted,
            ("Colors:Selection", "BackgroundNormal") => &mut palette.selection,
            ("General", "AccentColor") if palette.selection.is_none() => &mut palette.selection,
            _ => continue,
        };
        if let Some(colour) = kde_colour(value) {
            *slot = Some(colour);
        }
    }
    palette
}

/// `r,g,b` (or `r,g,b,a`) as KDE writes it.
fn kde_colour(value: &str) -> Option<String> {
    let parts: Vec<u8> = value
        .split(',')
        .map(|p| p.trim().parse().ok())
        .collect::<Option<_>>()?;
    match parts[..] {
        [r, g, b] | [r, g, b, _] => Some(hex(r, g, b)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kdeglobals_colours_are_read() {
        let text = "[General]\nAccentColor=1,2,3\n\n[Colors:View]\nBackgroundNormal=20,22,24\n\
            [Colors:Window]\nBackgroundNormal=32,35,38\nForegroundNormal=252,252,252\n\
            ForegroundInactive=161,169,177\n[Colors:Selection]\nBackgroundNormal=61,174,233\n\
            [Colors:Header]\nBackgroundNormal=39,44,49,255\n";
        let p = parse_kdeglobals(text);
        assert_eq!(p.window.as_deref(), Some("#202326"));
        assert_eq!(p.view.as_deref(), Some("#141618"));
        assert_eq!(p.header.as_deref(), Some("#272c31"));
        assert_eq!(p.text.as_deref(), Some("#fcfcfc"));
        assert_eq!(p.muted.as_deref(), Some("#a1a9b1"));
        // The selection colour wins over the general accent once it's read.
        assert_eq!(p.selection.as_deref(), Some("#3daee9"));
    }

    #[test]
    fn bad_kde_colours_are_skipped() {
        assert_eq!(kde_colour("1,2"), None);
        assert_eq!(kde_colour("a,b,c"), None);
        assert_eq!(kde_colour("300,0,0"), None);
    }
}

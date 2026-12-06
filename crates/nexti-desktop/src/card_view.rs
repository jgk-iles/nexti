//! The card area: one long-lived system webview (decision D3) loaded once
//! with a small "reviewer shell". Cards rendered by `nexti_core::render` are
//! swapped in with `nexti.show(...)`, never by navigating, so a new card
//! shows in about one frame.
//!
//! The shell is served from a private `nexti://` scheme with a strict CSP:
//! no network, media only from the collection's media folder. Deck
//! JavaScript still runs, sandboxed. Keys pressed while the webview has focus
//! come back over IPC so keyboard study works wherever focus is.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use gpui::{Bounds, Pixels, Window};

use crate::theme::Theme;
use wry::{
    Rect, WebView, WebViewBuilder,
    dpi::{LogicalPosition, LogicalSize},
    http::{Response, header::CONTENT_TYPE},
};

const SHELL: &str = r#"<!doctype html>
<html><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src nexti: http://nexti.localhost data:; media-src nexti: http://nexti.localhost; font-src nexti: http://nexti.localhost data:; style-src 'unsafe-inline' nexti: http://nexti.localhost; script-src 'unsafe-inline' nexti: http://nexti.localhost; connect-src 'none'">
<base href="BASE/media/">
<style>
@font-face{font-family:"Source Serif 4";font-weight:400;src:url(BASE/nexti-fonts/SourceSerif4-Regular.ttf)}
@font-face{font-family:"Source Serif 4";font-weight:600;src:url(BASE/nexti-fonts/SourceSerif4-Semibold.ttf)}
@font-face{font-family:"Source Serif 4";font-style:italic;src:url(BASE/nexti-fonts/SourceSerif4-It.ttf)}
html,body{margin:0;padding:0;min-height:100%;background:var(--nx-surface,white)}
body{padding:32px 40px;box-sizing:border-box}
.card{font-family:arial;font-size:20px;text-align:center;color:black;background-color:white}
.cloze{font-weight:bold;color:blue}
.nightMode .cloze{color:lightblue}
body.card.nightMode{background-color:var(--nx-surface);color:var(--nx-text)}
.nexti-error{color:#b00;font-family:system-ui;font-size:14px}
.replay-button{border:none;background:var(--nx-raised,#e9eef7);color:var(--nx-text,black);border-radius:50%;width:36px;height:36px;cursor:pointer;font-size:14px;vertical-align:middle}
#typeans{font-size:18px;padding:4px 8px}
</style>
<style id="nt-css"></style>
<style>
/* Nexti's own card style, used when a note type still has Anki's default CSS. */
body.nx-default{font-family:"Source Serif 4",Georgia,"Noto Serif CJK JP","Noto Serif JP",serif;font-size:28px;line-height:1.45;text-align:center;color:var(--nx-text);background:var(--nx-surface);min-height:100vh;display:flex;flex-direction:column;justify-content:center}
body.nx-default #qa{max-width:36em;margin:0 auto;width:100%}
body.nx-default hr#answer{border:0;height:1px;background:var(--nx-line);width:64px;margin:28px auto}
body.nx-default .cloze{color:var(--nx-accent);font-weight:600}
body.nx-default code,body.nx-default pre{font-family:"JetBrains Mono",ui-monospace,monospace;font-size:.6em;background:var(--nx-base);border-radius:8px;padding:.15em .4em}
body.nx-default pre{padding:12px 16px;text-align:left}
body.nx-default img{max-width:100%;border-radius:10px}
body.nx-default ruby rt{font-size:.5em;color:var(--nx-muted)}
</style>
<style id="nx-theme"></style>
</head><body class="card"><div id="qa"></div>
<script>
window.nexti = {
  dark: false,
  theme(vars, dark) {
    document.getElementById('nx-theme').textContent = vars;
    this.dark = dark;
    document.body.classList.toggle('nightMode', dark);
    document.body.classList.toggle('night_mode', dark);
  },
  show(css, html, ord, nexti) {
    document.getElementById('nt-css').textContent = css;
    const qa = document.getElementById('qa');
    qa.innerHTML = html;
    for (const old of qa.querySelectorAll('script')) {
      const s = document.createElement('script');
      for (const a of old.attributes) s.setAttribute(a.name, a.value);
      s.textContent = old.textContent;
      old.replaceWith(s);
    }
    document.body.className = 'card card' + ord + (this.dark ? ' nightMode night_mode' : '') + (nexti ? ' nx-default' : '');
    window.scrollTo(0, 0);
  },
  clear() { document.getElementById('qa').innerHTML = ''; }
};
document.addEventListener('keydown', (e) => {
  const t = e.target;
  if (t && t.closest && t.closest('input,textarea,[contenteditable]')) {
    if (e.key !== 'Enter' && e.key !== 'Escape') return;
  }
  window.ipc.postMessage('key:' + e.key);
});
window.ipc.postMessage('ready');
</script></body></html>"#;

pub enum FromWeb {
    Ready,
    Key(String),
}

pub struct CardView {
    webview: WebView,
    pub rx: mpsc::Receiver<FromWeb>,
}

impl CardView {
    pub fn new(window: &Window, media_dir: PathBuf, theme: &Theme) -> wry::Result<Self> {
        let (tx, rx) = mpsc::channel();
        let webview = WebViewBuilder::new()
            .with_custom_protocol("nexti".into(), move |_id, req| {
                protocol(req.uri().path(), &media_dir)
            })
            .with_ipc_handler(move |req| {
                let body = req.body();
                let msg = match body.as_str() {
                    "ready" => FromWeb::Ready,
                    k => FromWeb::Key(k.trim_start_matches("key:").to_string()),
                };
                tx.send(msg).ok();
            })
            .with_url(base_url())
            .with_background_color(background(theme))
            .with_visible(false)
            .build_as_child(&ParentWindow(window))?;
        Ok(Self { webview, rx })
    }

    /// Show one side of a card. `nexti_style` uses Nexti's own card style
    /// (for note types that still have Anki's default CSS).
    pub fn show(&self, css: &str, html: &str, ordinal: u16, nexti_style: bool) {
        let js = format!(
            "nexti.show({}, {}, {}, {})",
            js_string(css),
            js_string(html),
            ordinal + 1,
            nexti_style
        );
        self.webview.evaluate_script(&js).ok();
    }

    /// Apply the app theme: CSS variables, Anki's night-mode classes, and the
    /// background shown before a card loads.
    pub fn set_theme(&self, theme: &Theme) {
        let js = format!(
            "nexti.theme({}, {})",
            js_string(&theme.css_vars()),
            theme.is_dark()
        );
        self.webview.evaluate_script(&js).ok();
        self.webview.set_background_color(background(theme)).ok();
    }

    pub fn clear(&self) {
        self.webview.evaluate_script("nexti.clear()").ok();
    }

    pub fn set_visible(&self, visible: bool) {
        self.webview.set_visible(visible).ok();
    }

    pub fn set_bounds(&self, bounds: Bounds<Pixels>) {
        self.webview
            .set_bounds(Rect {
                position: LogicalPosition::new(
                    f32::from(bounds.origin.x),
                    f32::from(bounds.origin.y),
                )
                .into(),
                size: LogicalSize::new(f32::from(bounds.size.width), f32::from(bounds.size.height))
                    .into(),
            })
            .ok();
    }
}

fn background(theme: &Theme) -> wry::RGBA {
    let b = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    let c = theme.surface;
    (b(c.r), b(c.g), b(c.b), 255)
}

/// Card fonts, bundled so cards never load anything from the network.
fn bundled_font(name: &str) -> Option<&'static [u8]> {
    Some(match name {
        "SourceSerif4-Regular.ttf" => {
            include_bytes!("../assets/fonts/source-serif-4/SourceSerif4-Regular.ttf")
        }
        "SourceSerif4-Semibold.ttf" => {
            include_bytes!("../assets/fonts/source-serif-4/SourceSerif4-Semibold.ttf")
        }
        "SourceSerif4-It.ttf" => {
            include_bytes!("../assets/fonts/source-serif-4/SourceSerif4-It.ttf")
        }
        _ => return None,
    })
}

fn base_url() -> &'static str {
    // WebView2 maps custom schemes to http://<scheme>.localhost.
    if cfg!(windows) {
        "http://nexti.localhost/"
    } else {
        "nexti://localhost/"
    }
}

/// `nexti://` handler: the shell at the root, collection media under
/// `/media/`, nothing else.
fn protocol(path: &str, media_dir: &Path) -> Response<Cow<'static, [u8]>> {
    let not_found = || {
        Response::builder()
            .status(404)
            .body(Cow::Borrowed(&b""[..]))
            .unwrap()
    };
    if path == "/" || path == "/shell.html" {
        let shell = SHELL.replace("BASE", base_url().trim_end_matches('/'));
        return Response::builder()
            .header(CONTENT_TYPE, "text/html; charset=utf-8")
            .body(Cow::Owned(shell.into_bytes()))
            .unwrap();
    }
    if let Some(name) = path.strip_prefix("/nexti-fonts/") {
        return match bundled_font(name) {
            Some(bytes) => Response::builder()
                .header(CONTENT_TYPE, "font/ttf")
                .body(Cow::Borrowed(bytes))
                .unwrap(),
            None => not_found(),
        };
    }
    let Some(name) = path.strip_prefix("/media/") else {
        return not_found();
    };
    let name = percent_decode(name);
    // Media names are flat; refuse anything that could leave the folder.
    if name.is_empty() || name.contains('/') || name.contains('\\') || name.starts_with('.') {
        return not_found();
    }
    match std::fs::read(media_dir.join(&name)) {
        Ok(bytes) => Response::builder()
            .header(CONTENT_TYPE, mime_for(&name))
            .body(Cow::Owned(bytes))
            .unwrap(),
        Err(_) => not_found(),
    }
}

fn mime_for(name: &str) -> &'static str {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "mp3" => "audio/mpeg",
        "ogg" | "oga" => "audio/ogg",
        "opus" => "audio/opus",
        "wav" => "audio/wav",
        "m4a" => "audio/mp4",
        "flac" => "audio/flac",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "css" => "text/css",
        "js" => "text/javascript",
        _ => "application/octet-stream",
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let (Some(h), Some(l)) = (
                bytes.get(i + 1).and_then(|&b| hex(b)),
                bytes.get(i + 2).and_then(|&b| hex(b)),
            )
        {
            out.push(h * 16 + l);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn js_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '<' => out.push_str("\\u003c"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Parent handle for wry. On Linux, GPUI's X11 backend hands out an XCB handle
/// but wry only accepts Xlib ones; both name the same X window, so convert.
struct ParentWindow<'a>(&'a Window);

impl wry::raw_window_handle::HasWindowHandle for ParentWindow<'_> {
    fn window_handle(
        &self,
    ) -> Result<wry::raw_window_handle::WindowHandle<'_>, wry::raw_window_handle::HandleError> {
        use wry::raw_window_handle::{HasWindowHandle, RawWindowHandle, WindowHandle};
        let handle = HasWindowHandle::window_handle(self.0)?;
        match handle.as_raw() {
            RawWindowHandle::Xcb(xcb) => {
                let xlib = wry::raw_window_handle::XlibWindowHandle::new(xcb.window.get().into());
                // SAFETY: same X window as the borrowed GPUI handle, which outlives `self`.
                Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Xlib(xlib)) })
            }
            _ => Ok(handle),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serves_media_and_refuses_escapes() {
        let dir = std::env::temp_dir().join(format!("nexti-cv-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("日本 語.png"), b"png").unwrap();
        let ok = protocol("/media/%E6%97%A5%E6%9C%AC%20%E8%AA%9E.png", &dir);
        assert_eq!(ok.status(), 200);
        assert_eq!(ok.headers()[CONTENT_TYPE], "image/png");
        for bad in [
            "/media/../secret",
            "/media/%2E%2E%2Fsecret",
            "/media/a/b",
            "/etc/passwd",
            "/media/",
        ] {
            assert_eq!(protocol(bad, &dir).status(), 404, "{bad}");
        }
        assert_eq!(protocol("/", &dir).status(), 200);
        assert_eq!(
            protocol("/nexti-fonts/SourceSerif4-Regular.ttf", &dir).status(),
            200
        );
        assert_eq!(protocol("/nexti-fonts/../x", &dir).status(), 404);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

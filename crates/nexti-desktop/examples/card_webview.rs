//! Spike for D3 (#3): a GPUI window whose card area is a system webview (wry),
//! with everything else drawn natively by GPUI.
//!
//! Shape this prototype tests, which is the recommendation in
//! `docs/spikes/d3-card-rendering.md`:
//! - One long-lived webview per window, loaded once with a "reviewer shell" page.
//!   Cards are swapped in with `evaluate_script`, never by navigating, so a new
//!   card costs about one frame instead of a page load.
//! - The shell is served from a private `nexti://` scheme with a strict CSP: no
//!   network, media only from the collection. Deck JS still runs (shared decks
//!   such as AnKing depend on it) but cannot reach the internet or the disk.
//! - Keys pressed while the webview has focus are forwarded to Rust over IPC, so
//!   keyboard-first review works wherever focus is.
//! - The webview reports "shown" after two animation frames, which gives a real
//!   swap latency on each platform's engine (WKWebView, WebView2, WebKitGTK).
//!
//! Run: `cargo run -p nexti-desktop --example card_webview`
//! Keys: Space shows the answer or moves to the next card. Esc quits.
//!
//! Platforms: macOS and Windows; Linux on X11 only (wry cannot parent a webview
//! to a Wayland surface that GTK does not own; see the spike write-up).

use std::{
    borrow::Cow,
    cell::RefCell,
    rc::Rc,
    sync::mpsc,
    time::{Duration, Instant},
};

use gpui::{
    App, Bounds, Context, FocusHandle, KeyDownEvent, Pixels, Window, WindowBounds, WindowOptions,
    canvas, div, prelude::*, px, rgb, size,
};
use gpui_platform::application;
use wry::{
    Rect, WebView, WebViewBuilder,
    dpi::{LogicalPosition, LogicalSize},
    http::{Response, header::CONTENT_TYPE},
};

/// The reviewer shell. Loaded once; `nexti.show` swaps cards in place and
/// re-runs their inline scripts, as Anki's reviewer does.
const SHELL: &str = r#"<!doctype html>
<html><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src nexti: data:; media-src nexti:; font-src nexti: data:; style-src 'unsafe-inline' nexti:; script-src 'unsafe-inline' nexti:; connect-src 'none'">
<style>html,body{margin:0;padding:20px;background:white}</style>
<style id="nt-css"></style>
</head><body class="card"><div id="qa"></div>
<script>
window.nexti = {
  show(css, html, ord, night) {
    document.getElementById('nt-css').textContent = css;
    const qa = document.getElementById('qa');
    qa.innerHTML = html;
    for (const old of qa.querySelectorAll('script')) {
      const s = document.createElement('script');
      for (const a of old.attributes) s.setAttribute(a.name, a.value);
      s.textContent = old.textContent;
      old.replaceWith(s);
    }
    document.body.className = 'card card' + ord + (night ? ' nightMode night_mode' : '');
    requestAnimationFrame(() => requestAnimationFrame(() => window.ipc.postMessage('shown')));
  }
};
document.addEventListener('keydown', (e) => {
  const t = e.target;
  if (t && t.closest && t.closest('input,textarea,[contenteditable]')) return;
  window.ipc.postMessage('key:' + e.key);
});
window.ipc.postMessage('ready');
</script></body></html>"#;

const STOCK_CSS: &str = ".card { font-family: arial; font-size: 20px; text-align: center; color: black; background-color: white; }\n.cloze { font-weight: bold; color: blue; }";

/// (question, answer) pairs, already rendered by the template engine.
const CARDS: &[(&str, &str)] = &[
    (
        "What is the capital of <b>Australia</b>?",
        "What is the capital of <b>Australia</b>?<hr id=answer>Canberra",
    ),
    (
        "The <i>mitochondria</i> is the <span class=cloze>[...]</span> of the cell.",
        "The <i>mitochondria</i> is the <span class=cloze>powerhouse</span> of the cell.",
    ),
    (
        "Roots of <math><mi>a</mi><msup><mi>x</mi><mn>2</mn></msup><mo>+</mo><mi>b</mi><mi>x</mi><mo>+</mo><mi>c</mi></math>?",
        "<math display=\"block\"><mi>x</mi><mo>=</mo><mfrac><mrow><mo>−</mo><mi>b</mi><mo>±</mo><msqrt><mrow><msup><mi>b</mi><mn>2</mn></msup><mo>−</mo><mn>4</mn><mi>a</mi><mi>c</mi></mrow></msqrt></mrow><mrow><mn>2</mn><mi>a</mi></mrow></mfrac></math>",
    ),
    (
        "Card script runs here: <span id=js>(script did not run)</span><script>document.getElementById('js').textContent = 'deck JS ran';</script>",
        "Network is blocked by CSP: <span id=net>checking…</span><script>fetch('https://example.com').then(()=>{document.getElementById('net').textContent='NOT blocked'}).catch(()=>{document.getElementById('net').textContent='blocked'});</script>",
    ),
];

enum FromWeb {
    Ready,
    Shown,
    Key(String),
}

struct Review {
    webview: Rc<WebView>,
    rx: mpsc::Receiver<FromWeb>,
    focus: FocusHandle,
    index: usize,
    answer_shown: bool,
    ready: bool,
    sent_at: Option<Instant>,
    last_swap: Option<Duration>,
    /// Card area bounds from the last layout, pushed to the webview in prepaint.
    card_bounds: Rc<RefCell<Bounds<Pixels>>>,
}

impl Review {
    fn show_current(&mut self) {
        let (q, a) = CARDS[self.index];
        let html = if self.answer_shown { a } else { q };
        let js = format!(
            "nexti.show({}, {}, 1, false)",
            js_string(STOCK_CSS),
            js_string(html)
        );
        self.sent_at = Some(Instant::now());
        self.webview.evaluate_script(&js).ok();
    }

    fn advance(&mut self, cx: &mut Context<Self>) {
        if self.answer_shown {
            self.index = (self.index + 1) % CARDS.len();
            self.answer_shown = false;
        } else {
            self.answer_shown = true;
        }
        self.show_current();
        cx.notify();
    }

    fn handle_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        match key {
            " " | "space" => self.advance(cx),
            "Escape" | "escape" => window.remove_window(),
            _ => {}
        }
    }

    fn poll_web(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                FromWeb::Ready => {
                    self.ready = true;
                    self.show_current();
                }
                FromWeb::Shown => {
                    if let Some(t) = self.sent_at.take() {
                        self.last_swap = Some(t.elapsed());
                        eprintln!("card swap visible after {:?}", t.elapsed());
                    }
                    cx.notify();
                }
                FromWeb::Key(k) => self.handle_key(&k, window, cx),
            }
        }
    }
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

/// `nexti://` handler: the shell at the root; a real app would serve
/// collection media here and refuse everything else.
fn protocol(path: &str) -> Response<Cow<'static, [u8]>> {
    match path {
        "/" | "/shell.html" => Response::builder()
            .header(CONTENT_TYPE, "text/html; charset=utf-8")
            .body(Cow::Borrowed(SHELL.as_bytes()))
            .unwrap(),
        _ => Response::builder()
            .status(404)
            .body(Cow::Borrowed(&b""[..]))
            .unwrap(),
    }
}

fn shell_url() -> &'static str {
    // WebView2 maps custom schemes to http://<scheme>.localhost.
    if cfg!(windows) {
        "http://nexti.localhost/"
    } else {
        "nexti://localhost/"
    }
}

impl Render for Review {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.poll_web(window, cx);
        let card_bounds = self.card_bounds.clone();
        let webview = self.webview.clone();
        let status = match (self.ready, self.last_swap) {
            (false, _) => "loading webview…".to_string(),
            (true, Some(d)) => format!(
                "card {}/{} · swap {:.1} ms",
                self.index + 1,
                CARDS.len(),
                d.as_secs_f64() * 1000.0
            ),
            (true, None) => format!("card {}/{}", self.index + 1, CARDS.len()),
        };
        let label = if self.answer_shown {
            "Next card (Space)"
        } else {
            "Show answer (Space)"
        };

        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                let key = e.keystroke.key.clone();
                this.handle_key(&key, window, cx);
            }))
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(0x111318))
            .text_color(rgb(0xe8e8ea))
            .child(
                div()
                    .px_4()
                    .py_2()
                    .text_sm()
                    .text_color(rgb(0x9a9aa2))
                    .child(format!("Nexti · D3 spike · {status}")),
            )
            // Card area: GPUI lays it out; the webview is moved over it in prepaint.
            .child(
                div().flex_1().m_4().child(
                    canvas(
                        move |bounds, _window, _cx| {
                            *card_bounds.borrow_mut() = bounds;
                            webview
                                .set_bounds(Rect {
                                    position: LogicalPosition::new(
                                        f32::from(bounds.origin.x),
                                        f32::from(bounds.origin.y),
                                    )
                                    .into(),
                                    size: LogicalSize::new(
                                        f32::from(bounds.size.width),
                                        f32::from(bounds.size.height),
                                    )
                                    .into(),
                                })
                                .ok();
                        },
                        |_, _, _, _| {},
                    )
                    .size_full(),
                ),
            )
            .child(
                div().flex().justify_center().pb_4().child(
                    div()
                        .id("advance")
                        .px_4()
                        .py_2()
                        .rounded_md()
                        .bg(rgb(0x2a2d36))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| this.advance(cx)))
                        .child(label),
                ),
            )
    }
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

fn main() {
    #[cfg(target_os = "linux")]
    gtk::init().expect("GTK is needed for WebKitGTK on Linux");

    application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(720.), px(640.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| {
                let (tx, rx) = mpsc::channel();
                let webview = WebViewBuilder::new()
                    .with_custom_protocol("nexti".into(), |_id, req| protocol(req.uri().path()))
                    .with_ipc_handler(move |req| {
                        let body = req.body();
                        let msg = match body.as_str() {
                            "ready" => FromWeb::Ready,
                            "shown" => FromWeb::Shown,
                            k => FromWeb::Key(k.trim_start_matches("key:").to_string()),
                        };
                        tx.send(msg).ok();
                    })
                    .with_url(shell_url())
                    .build_as_child(&ParentWindow(window))
                    .expect("create card webview");

                let view = cx.new(|cx| Review {
                    webview: Rc::new(webview),
                    rx,
                    focus: cx.focus_handle(),
                    index: 0,
                    answer_shown: false,
                    ready: false,
                    sent_at: None,
                    last_swap: None,
                    card_bounds: Rc::default(),
                });
                let focus = view.read(cx).focus.clone();
                focus.focus(window, cx);

                // Drain webview messages (and pump GTK on Linux) about once a frame.
                let weak = view.downgrade();
                window
                    .spawn(cx, async move |cx| {
                        loop {
                            cx.background_executor()
                                .timer(Duration::from_millis(8))
                                .await;
                            #[cfg(target_os = "linux")]
                            while gtk::events_pending() {
                                gtk::main_iteration_do(false);
                            }
                            let alive = cx.update(|window, cx| {
                                weak.update(cx, |this, cx| this.poll_web(window, cx))
                                    .is_ok()
                            });
                            if !matches!(alive, Ok(true)) {
                                break;
                            }
                        }
                    })
                    .detach();
                view
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}

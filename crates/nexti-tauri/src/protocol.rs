//! The private `nexti://` scheme: the card shell, bundled fonts and the
//! collection's media. Cards load in a sandboxed iframe (scripts allowed,
//! no same-origin, so no IPC and no access to the app) whose CSP forbids
//! all network access. The app talks to it with `postMessage` only.

use std::borrow::Cow;
use std::path::Path;

use tauri::http::{Response, header::CONTENT_TYPE};

/// Where the scheme is served on this platform (Tauri maps custom schemes
/// to `http://<scheme>.localhost` on Windows and Android).
#[cfg(any(windows, target_os = "android"))]
pub const BASE: &str = "http://nexti.localhost";
#[cfg(not(any(windows, target_os = "android")))]
pub const BASE: &str = "nexti://localhost";

const CARD_SHELL: &str = r#"<!doctype html>
<html><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src nexti: http://nexti.localhost data:; media-src nexti: http://nexti.localhost; font-src nexti: http://nexti.localhost data:; style-src 'unsafe-inline' nexti: http://nexti.localhost; script-src 'unsafe-inline' nexti: http://nexti.localhost; connect-src 'none'">
<base href="BASE/media/">
<style>
@font-face{font-family:"Source Serif 4";font-weight:400;src:url(BASE/fonts/SourceSerif4-Regular.ttf)}
@font-face{font-family:"Source Serif 4";font-weight:600;src:url(BASE/fonts/SourceSerif4-Semibold.ttf)}
@font-face{font-family:"Source Serif 4";font-style:italic;src:url(BASE/fonts/SourceSerif4-It.ttf)}
@font-face{font-family:"JetBrains Mono";font-weight:500;src:url(BASE/fonts/JetBrainsMono-Medium.ttf)}
html,body{margin:0;padding:0;min-height:100%;background:var(--nx-surface,white)}
body{padding:32px 40px;box-sizing:border-box}
.card{font-family:arial;font-size:20px;text-align:center;color:black;background-color:white}
.cloze{font-weight:bold;color:blue}
.nightMode .cloze{color:lightblue}
body.card.nightMode{background-color:var(--nx-surface);color:var(--nx-text)}
.replay-button{border:none;background:var(--nx-raised,#e9eef7);color:var(--nx-text,black);border-radius:50%;width:36px;height:36px;cursor:pointer;font-size:14px;vertical-align:middle}
#typeans{font-size:18px;padding:4px 8px}
.nightMode input#typeans{background:var(--nx-base);color:var(--nx-text);border:1px solid var(--nx-line);border-radius:6px}
video.nx-video{max-width:100%;border-radius:10px}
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
body.nx-default input#typeans{font:inherit;font-size:.75em;width:min(16em,90%);box-sizing:border-box;padding:10px 16px;text-align:center;background:var(--nx-base);color:var(--nx-text);border:1px solid var(--nx-line);border-radius:12px;outline:none;transition:border-color 120ms}
body.nx-default input#typeans:focus{border-color:var(--nx-accent)}
</style>
<style id="nx-theme"></style>
</head><body class="card"><div id="qa"></div>
<script>
(() => {
  // Play a side's sounds, videos and speech in order when it appears, as
  // Anki does. The core marks which ones are new on this side.
  let playToken = 0;
  let playing = null;
  function stopMedia() {
    playToken += 1;
    if (playing && playing.pause) playing.pause();
    playing = null;
    if (window.speechSynthesis) speechSynthesis.cancel();
  }
  let side = { answer: false, replayQuestion: true };
  function autoplay(root, all) {
    stopMedia();
    const token = playToken;
    const items = [...root.querySelectorAll(all ? '[data-autoplay]' : '[data-autoplay="1"]')];
    const next = (i) => {
      if (token !== playToken || i >= items.length) return;
      const el = items[i];
      const done = () => next(i + 1);
      if (el.tagName === 'VIDEO') {
        playing = el;
        el.onended = done;
        el.play().catch(done);
      } else if (el.dataset.sound) {
        const a = new Audio(el.dataset.sound);
        playing = a;
        a.onended = done;
        a.onerror = done;
        a.play().catch(done);
      } else if (el.dataset.ttsText && window.speechSynthesis) {
        const u = new SpeechSynthesisUtterance(el.dataset.ttsText);
        u.lang = el.dataset.ttsLang;
        u.rate = +el.dataset.ttsSpeed || 1;
        u.onend = done;
        u.onerror = done;
        speechSynthesis.speak(u);
      } else {
        done();
      }
    };
    next(0);
  }
  // Each update swaps only what changed, in one step: rewriting an unchanged
  // stylesheet makes WebKit restyle (and can re-fetch its fonts), and a
  // freshly inserted image paints blank until decoded, both of which show
  // as a flash when the answer is revealed.
  const qa = document.getElementById('qa');
  const styles = {};
  let seq = 0;
  function setStyle(id, text) {
    if (styles[id] === text) return;
    styles[id] = text;
    document.getElementById(id).textContent = text;
  }
  async function show(m) {
    const mine = ++seq;
    const next = document.createElement('div');
    next.innerHTML = m.html;
    const imgs = [...next.querySelectorAll('img')];
    if (imgs.length) {
      // Wait briefly for images to decode so they appear with the text.
      await Promise.race([
        Promise.all(imgs.map((i) => i.decode().catch(() => {}))),
        new Promise((r) => setTimeout(r, 150)),
      ]);
      if (mine !== seq) return;
    }
    setStyle('nx-theme', m.vars);
    setStyle('nt-css', m.css);
    qa.replaceChildren(...next.childNodes);
    for (const old of qa.querySelectorAll('script')) {
      const s = document.createElement('script');
      for (const a of old.attributes) s.setAttribute(a.name, a.value);
      s.textContent = old.textContent;
      old.replaceWith(s);
    }
    const cls = 'card card' + m.ord + (m.dark ? ' nightMode night_mode' : '') + (m.nexti ? ' nx-default' : '');
    if (document.body.className !== cls) document.body.className = cls;
    window.scrollTo(0, 0);
    const box = qa.querySelector('input#typeans');
    if (box) box.focus();
    side = { answer: !!m.answer, replayQuestion: m.replayQuestion !== false };
    if (m.autoplay !== false) autoplay(qa, false);
    else stopMedia();
  }
  window.addEventListener('message', (e) => {
    if (e.source !== window.parent || !e.data || typeof e.data !== 'object') return;
    if (e.data.type === 'show') show(e.data);
    if (e.data.type === 'clear') { seq++; stopMedia(); qa.replaceChildren(); }
    if (e.data.type === 'stop') stopMedia();
    // Replay: everything on the question; on the answer, the question's
    // media too unless the deck skips it.
    if (e.data.type === 'replay') autoplay(qa, !side.answer || side.replayQuestion);
  });
  // Keys pressed inside the card go back to the app, so study keys work
  // wherever focus is (typing into a card's own input is left alone).
  document.addEventListener('keydown', (e) => {
    const t = e.target;
    if (t && t.closest && t.closest('input,textarea,[contenteditable]')) {
      if (e.key !== 'Enter' && e.key !== 'Escape') return;
    }
    window.parent.postMessage({ type: 'key', key: e.key, ctrl: e.ctrlKey || e.metaKey }, '*');
  });
  // A {{type:…}} answer box: report what is typed, so the app can mark it
  // when the answer is revealed.
  document.addEventListener('input', (e) => {
    if (e.target && e.target.id === 'typeans') {
      window.parent.postMessage({ type: 'typed', value: e.target.value }, '*');
    }
  });
  window.parent.postMessage({ type: 'ready' }, '*');
})();
</script></body></html>"#;

pub fn respond(path: &str, media_dir: &Path) -> Response<Cow<'static, [u8]>> {
    let not_found = || {
        Response::builder()
            .status(404)
            .body(Cow::Borrowed(&b""[..]))
            .unwrap()
    };
    let ok = |mime: &str, body: Cow<'static, [u8]>| {
        Response::builder()
            .header(CONTENT_TYPE, mime)
            // Fonts are fetched in CORS mode from the app's own origin.
            .header("Access-Control-Allow-Origin", "*")
            .body(body)
            .unwrap()
    };
    if path == "/card.html" {
        let shell = CARD_SHELL.replace("BASE", BASE);
        return ok("text/html; charset=utf-8", Cow::Owned(shell.into_bytes()));
    }
    if let Some(name) = path.strip_prefix("/fonts/") {
        return match bundled_font(name) {
            Some(bytes) => ok("font/ttf", Cow::Borrowed(bytes)),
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
        Ok(bytes) => ok(mime_for(&name), Cow::Owned(bytes)),
        Err(_) => not_found(),
    }
}

/// The same bundled fonts as the GPUI app, shared from its assets folder.
fn bundled_font(name: &str) -> Option<&'static [u8]> {
    macro_rules! font {
        ($dir:literal, $file:literal) => {
            include_bytes!(concat!(
                "../../nexti-desktop/assets/fonts/",
                $dir,
                "/",
                $file
            ))
            .as_slice()
        };
    }
    Some(match name {
        "Inter-Regular.ttf" => font!("inter", "Inter-Regular.ttf"),
        "Inter-Medium.ttf" => font!("inter", "Inter-Medium.ttf"),
        "Inter-SemiBold.ttf" => font!("inter", "Inter-SemiBold.ttf"),
        "Inter-Bold.ttf" => font!("inter", "Inter-Bold.ttf"),
        "JetBrainsMono-Medium.ttf" => font!("jetbrains-mono", "JetBrainsMono-Medium.ttf"),
        "SourceSerif4-Regular.ttf" => font!("source-serif-4", "SourceSerif4-Regular.ttf"),
        "SourceSerif4-Semibold.ttf" => font!("source-serif-4", "SourceSerif4-Semibold.ttf"),
        "SourceSerif4-It.ttf" => font!("source-serif-4", "SourceSerif4-It.ttf"),
        _ => return None,
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serves_media_and_refuses_escapes() {
        let dir = std::env::temp_dir().join(format!("nexti-tauri-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("日本 語.png"), b"png").unwrap();
        let ok = respond("/media/%E6%97%A5%E6%9C%AC%20%E8%AA%9E.png", &dir);
        assert_eq!(ok.status(), 200);
        assert_eq!(ok.headers()[CONTENT_TYPE], "image/png");
        for bad in [
            "/media/../secret",
            "/media/%2E%2E%2Fsecret",
            "/media/a/b",
            "/etc/passwd",
            "/media/",
            "/fonts/../x",
        ] {
            assert_eq!(respond(bad, &dir).status(), 404, "{bad}");
        }
        assert_eq!(respond("/card.html", &dir).status(), 200);
        assert_eq!(respond("/fonts/Inter-Regular.ttf", &dir).status(), 200);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

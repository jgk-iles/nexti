//! Audio, video and text-to-speech tags.
//!
//! - `[sound:file]` becomes a replay button, or an inline `<video>` for video
//!   files (Anki plays those in an external player).
//! - `{{tts en_US voices=… speed=…:Field}}` becomes Anki's
//!   `[anki:tts lang=…]text[/anki:tts]` tag, and that tag becomes a button that
//!   speaks the text with the system voice (Web Speech API).
//!
//! Every button carries `data-autoplay="1"` unless it came from
//! `{{FrontSide}}` on the answer side, so clients can play a side's media in
//! order when it appears without replaying the question (Anki's default).

use super::{escape, strip_html};

/// Marks inserted into the question's text when it is reused through
/// `{{FrontSide}}`; they never reach the finished HTML.
const FRONT_SOUND: &str = "[nx-front-sound:";
const FRONT_TTS: &str = "[anki:tts nx-front ";

const VIDEO_EXTS: &[&str] = &[
    "mp4", "webm", "mkv", "mov", "ogv", "m4v", "avi", "mpg", "mpeg", "3gp",
];

/// The `tts` filter: wrap a field's text in Anki's TTS tag.
pub(super) fn tts_tag(options: &str, text: &str) -> String {
    format!("[anki:tts lang={}]{text}[/anki:tts]", options.trim())
}

/// Tag the question's media so the answer side does not autoplay it again.
pub(super) fn mark_front_side(front: &str) -> String {
    front
        .replace("[sound:", FRONT_SOUND)
        .replace("[anki:tts ", FRONT_TTS)
}

/// Replace sound and TTS tags in a rendered side with playable HTML.
pub(super) fn render(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    loop {
        let next = [
            ("[sound:", Kind::Sound(true)),
            (FRONT_SOUND, Kind::Sound(false)),
            ("[anki:tts", Kind::Tts),
        ]
        .into_iter()
        .filter_map(|(pat, kind)| rest.find(pat).map(|i| (i, pat, kind)))
        .min_by_key(|(i, _, _)| *i);
        let Some((start, pat, kind)) = next else {
            break;
        };
        match kind {
            Kind::Sound(autoplay) => {
                let body = start + pat.len();
                let Some(len) = rest[body..].find(']') else {
                    break;
                };
                out.push_str(&rest[..start]);
                out.push_str(&media(&rest[body..body + len], autoplay));
                rest = &rest[body + len + 1..];
            }
            Kind::Tts => {
                let Some(open_len) = rest[start..].find(']') else {
                    break;
                };
                let opts = &rest[start + pat.len()..start + open_len];
                let body = start + open_len + 1;
                let Some(len) = rest[body..].find("[/anki:tts]") else {
                    break;
                };
                out.push_str(&rest[..start]);
                out.push_str(&tts_button(opts, &rest[body..body + len]));
                rest = &rest[body + len + "[/anki:tts]".len()..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[derive(Clone, Copy)]
enum Kind {
    /// The flag says whether the sound should autoplay.
    Sound(bool),
    Tts,
}

fn is_video(file: &str) -> bool {
    let ext = file.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    file.contains('.') && VIDEO_EXTS.contains(&ext.as_str())
}

fn media(file: &str, autoplay: bool) -> String {
    let file = escape(file);
    let auto = if autoplay { "1" } else { "0" };
    if is_video(&file) {
        format!(
            r#"<video class="nx-video" src="{file}" data-autoplay="{auto}" controls playsinline preload="metadata"></video>"#
        )
    } else {
        format!(
            r#"<button class="replay-button soundLink" data-sound="{file}" data-autoplay="{auto}" onclick="new Audio(this.dataset.sound).play()" aria-label="Play {file}">▶</button>"#
        )
    }
}

/// Inline so it works in any client's card webview without a script bundle.
const SPEAK: &str = "if(window.speechSynthesis){var d=this.dataset,u=new SpeechSynthesisUtterance(d.ttsText);u.lang=d.ttsLang;u.rate=+d.ttsSpeed||1;var v=speechSynthesis.getVoices().filter(function(x){return (d.ttsVoices||'').split(',').indexOf(x.name)>=0})[0];if(v)u.voice=v;speechSynthesis.cancel();speechSynthesis.speak(u)}";

fn tts_button(opts: &str, text: &str) -> String {
    let mut lang = None;
    let mut voices = String::new();
    let mut speed = String::from("1");
    let mut blank = String::from("blank");
    let mut autoplay = true;
    for word in opts.split_whitespace() {
        match word.split_once('=') {
            Some(("lang", v)) => lang = Some(v.replace('_', "-")),
            Some(("voices", v)) => voices = v.replace('_', " "),
            Some(("speed", v)) => speed = v.to_owned(),
            Some(("cloze_blank", v)) => blank = v.to_owned(),
            None if word == "nx-front" => autoplay = false,
            _ => {}
        }
    }
    let Some(lang) = lang else {
        return super::error_html("Text-to-speech needs a language, like {{tts en_US:Field}}.");
    };
    let spoken = strip_html(text).replace("[...]", &blank);
    let spoken = spoken.trim();
    if spoken.is_empty() {
        return String::new();
    }
    format!(
        r#"<button class="replay-button soundLink nx-tts" data-tts-text="{}" data-tts-lang="{}" data-tts-voices="{}" data-tts-speed="{}" data-autoplay="{}" onclick="{SPEAK}" aria-label="Speak">▶</button>"#,
        escape(spoken),
        escape(&lang),
        escape(&voices),
        escape(&speed),
        if autoplay { "1" } else { "0" },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sounds_videos_and_front_side() {
        let out = render("a [sound:x.mp3] b [sound:clip.MP4] [nx-front-sound:q.ogg]");
        assert!(
            out.contains(r#"data-sound="x.mp3" data-autoplay="1""#),
            "{out}"
        );
        assert!(
            out.contains(r#"<video class="nx-video" src="clip.MP4" data-autoplay="1""#),
            "{out}"
        );
        assert!(
            out.contains(r#"data-sound="q.ogg" data-autoplay="0""#),
            "{out}"
        );
        assert!(!out.contains('['), "{out}");
        assert_eq!(
            mark_front_side("[sound:a.mp3][anki:tts lang=ja_JP]x[/anki:tts]"),
            "[nx-front-sound:a.mp3][anki:tts nx-front lang=ja_JP]x[/anki:tts]"
        );
    }

    #[test]
    fn tts_buttons() {
        let out = render(&tts_tag(
            "ja_JP voices=Apple_Kyoko speed=0.8",
            "<b>猫</b> [...]",
        ));
        assert!(out.contains(r#"data-tts-text="猫 blank""#), "{out}");
        assert!(out.contains(r#"data-tts-lang="ja-JP""#), "{out}");
        assert!(out.contains(r#"data-tts-voices="Apple Kyoko""#), "{out}");
        assert!(out.contains(r#"data-tts-speed="0.8""#), "{out}");
        assert!(out.contains("speechSynthesis"));
        assert!(render("[anki:tts]x[/anki:tts]").contains("nexti-error"));
        assert_eq!(render("[anki:tts lang=en_US] <br> [/anki:tts]"), "");
        // Unterminated tags are left alone rather than panicking.
        for t in ["[sound:", "[anki:tts lang=en", "[anki:tts lang=en]x"] {
            assert_eq!(render(t), t);
        }
    }
}

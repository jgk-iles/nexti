//! Media import helpers (M1.4): safe filenames and reference rewriting.
//!
//! Anki notes refer to media by bare filename: `<img src="cat.jpg">`,
//! `[sound:cat.mp3]`, and `url("_font.ttf")` in note type CSS. Nexti keeps the
//! same scheme, so most files keep their names. A file is renamed only when its
//! name is unsafe on some OS, or when the collection already holds a different
//! file under that name; every reference to it is then rewritten.

use std::collections::{BTreeSet, HashMap};

use unicode_normalization::UnicodeNormalization;

/// Make a filename safe on Windows, macOS and Linux. Returns it unchanged when
/// it already is (after NFC normalisation, which macOS file systems apply).
pub fn safe_name(name: &str) -> String {
    let mut out: String = name
        .nfc()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    // Windows drops trailing dots and spaces.
    while out.ends_with(['.', ' ']) {
        out.pop();
    }
    if out.is_empty() {
        out.push_str("unnamed");
    }
    let stem = out
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    const RESERVED: [&str; 22] = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if RESERVED.contains(&stem.as_str()) {
        out.insert(0, '_');
    }
    // Keep names a reasonable length for every file system (255 bytes),
    // preserving the extension.
    if out.len() > 200 {
        let (stem, ext) = split_ext(&out);
        let mut cut = 200 - ext.len().min(50);
        while !stem.is_char_boundary(cut) {
            cut -= 1;
        }
        out = format!("{}{}", &stem[..cut], ext);
    }
    out
}

/// A unique alternative for `name`: `cat.jpg` → `cat-1a2b3c4d.jpg`.
pub fn disambiguate(name: &str, sha1_hex: &str) -> String {
    let (stem, ext) = split_ext(name);
    format!("{stem}-{}{ext}", &sha1_hex[..8.min(sha1_hex.len())])
}

fn split_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    }
}

/// Every media filename referenced from `text`.
pub fn references(text: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    scan(text, |name| {
        found.insert(name.to_owned());
        None
    });
    found
}

/// Rewrite media references in `text` per `renames` (old name → new name).
pub fn rewrite(text: &str, renames: &HashMap<String, String>) -> String {
    if renames.is_empty() {
        return text.to_owned();
    }
    scan(text, |name| renames.get(name).cloned())
}

/// Walk `[sound:…]`, `src=…` and `url(…)` references. `f` gets each decoded
/// filename and may return a replacement; the rewritten text is returned.
fn scan(text: &str, mut f: impl FnMut(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let Some((start, kind)) = next_ref(rest) else {
            out.push_str(rest);
            return out;
        };
        let (prefix, after) = rest.split_at(start);
        out.push_str(prefix);
        let (open_len, value_len, close_len) = kind.measure(after);
        let value = &after[open_len..open_len + value_len];
        out.push_str(&after[..open_len]);
        let decoded = kind.decode(value);
        match (!decoded.is_empty()).then(|| f(&decoded)).flatten() {
            Some(new) => out.push_str(&kind.encode(&new, value)),
            None => out.push_str(value),
        }
        let consumed = open_len + value_len + close_len;
        out.push_str(&after[open_len + value_len..consumed]);
        rest = &after[consumed..];
    }
}

#[derive(Clone, Copy)]
enum RefKind {
    Sound,
    Src,
    Url,
}

fn next_ref(text: &str) -> Option<(usize, RefKind)> {
    let lower = text.to_ascii_lowercase();
    [
        (lower.find("[sound:"), RefKind::Sound),
        (find_src(&lower), RefKind::Src),
        (lower.find("url("), RefKind::Url),
    ]
    .into_iter()
    .filter_map(|(pos, kind)| pos.map(|p| (p, kind)))
    .min_by_key(|(p, _)| *p)
}

/// `src=` as an attribute: preceded by whitespace, so `data-src=` is skipped.
fn find_src(lower: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(i) = lower[from..].find("src") {
        let at = from + i;
        let before_ok = at > 0 && lower.as_bytes()[at - 1].is_ascii_whitespace();
        let after = lower[at + 3..].trim_start();
        if before_ok && after.starts_with('=') {
            return Some(at);
        }
        from = at + 3;
    }
    None
}

impl RefKind {
    /// (opening length, value length, closing length) at the start of `s`.
    fn measure(self, s: &str) -> (usize, usize, usize) {
        match self {
            Self::Sound => {
                let open = "[sound:".len();
                match s[open..].find(']') {
                    Some(end) => (open, end, 1),
                    None => (open, 0, 0),
                }
            }
            Self::Src => {
                let eq = s.find('=').unwrap_or(3) + 1;
                let ws = s[eq..].len() - s[eq..].trim_start().len();
                let open = eq + ws;
                quoted(s, open, |c| c.is_whitespace() || c == '>')
            }
            Self::Url => {
                let open = "url(".len();
                let ws = s[open..].len() - s[open..].trim_start().len();
                quoted(s, open + ws, |c| c == ')' || c.is_whitespace())
            }
        }
    }

    fn decode(self, value: &str) -> String {
        match self {
            Self::Sound => value.to_owned(),
            Self::Src | Self::Url => percent_decode(&unescape_html(value)),
        }
    }

    /// Encode a replacement name the same way the original was written.
    fn encode(self, new: &str, original: &str) -> String {
        match self {
            Self::Sound => new.to_owned(),
            Self::Src | Self::Url => {
                let percent = original.contains('%');
                let mut v = if percent {
                    percent_encode(new)
                } else {
                    new.to_owned()
                };
                if original.contains("&amp;") {
                    v = v.replace('&', "&amp;");
                }
                v
            }
        }
    }
}

/// Value starting at `open`: quoted with ' or ", or unquoted until `stop`.
fn quoted(s: &str, open: usize, stop: impl Fn(char) -> bool) -> (usize, usize, usize) {
    match s[open..].chars().next() {
        Some(q @ ('"' | '\'')) => {
            let inner = open + 1;
            match s[inner..].find(q) {
                Some(end) => (inner, end, 1),
                None => (inner, 0, 0),
            }
        }
        _ => {
            let len = s[open..].find(&stop).unwrap_or(s.len() - open);
            (open, len, 0)
        }
    }
}

fn unescape_html(s: &str) -> String {
    if !s.contains('&') {
        return s.to_owned();
    }
    s.replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", "\u{a0}")
        .replace("&amp;", "&")
}

fn percent_decode(s: &str) -> String {
    if !s.contains('%') {
        return s.to_owned();
    }
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let bytes = s.as_bytes();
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
    String::from_utf8(out).unwrap_or_else(|_| s.to_owned())
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_names() {
        assert_eq!(safe_name("cat.jpg"), "cat.jpg");
        assert_eq!(safe_name("日本 語.png"), "日本 語.png");
        assert_eq!(safe_name("a/b\\c:d?.png"), "a_b_c_d_.png");
        assert_eq!(safe_name("trailing. "), "trailing");
        assert_eq!(safe_name("con.mp3"), "_con.mp3");
        assert_eq!(safe_name(""), "unnamed");
        // NFD "é" becomes NFC.
        assert_eq!(safe_name("e\u{301}.png"), "\u{e9}.png");
        let long = format!("{}.mp3", "x".repeat(300));
        let short = safe_name(&long);
        assert!(short.len() <= 200 && short.ends_with(".mp3"));
    }

    #[test]
    fn disambiguates_with_hash() {
        assert_eq!(disambiguate("cat.jpg", "1a2b3c4d5e"), "cat-1a2b3c4d.jpg");
        assert_eq!(disambiguate("README", "ffffffff00"), "README-ffffffff");
    }

    #[test]
    fn finds_references() {
        let html = r#"<img src="cat.jpg"> <IMG SRC='dog one.png'> <img src=bird.gif>
            [sound:meow.mp3] <img data-src="lazy.png"> <img src="a%20b.png">
            <style>@font-face { src: url("_font.ttf"); } .x { background: url(bg.png) }</style>"#;
        let refs: Vec<_> = references(html).into_iter().collect();
        assert_eq!(
            refs,
            [
                "_font.ttf",
                "a b.png",
                "bg.png",
                "bird.gif",
                "cat.jpg",
                "dog one.png",
                "meow.mp3"
            ]
        );
    }

    #[test]
    fn rewrites_references_keeping_encoding() {
        let renames: HashMap<_, _> = [
            ("cat.jpg".to_owned(), "cat-1234abcd.jpg".to_owned()),
            ("a b.png".to_owned(), "a b-99.png".to_owned()),
            ("meow.mp3".to_owned(), "meow-2.mp3".to_owned()),
        ]
        .into();
        let html = r#"<img src="cat.jpg" alt="cat.jpg"> <img src="a%20b.png"> [sound:meow.mp3] <img src="keep.png">"#;
        assert_eq!(
            rewrite(html, &renames),
            r#"<img src="cat-1234abcd.jpg" alt="cat.jpg"> <img src="a%20b-99.png"> [sound:meow-2.mp3] <img src="keep.png">"#
        );
    }

    #[test]
    fn tolerates_broken_markup() {
        for html in [
            "[sound:unterminated",
            "<img src=\"unterminated",
            "url(",
            "src=",
            "%",
            "<img src=\"%é\">",
        ] {
            let _ = references(html);
            assert_eq!(rewrite(html, &HashMap::new()), html);
            let renames: HashMap<_, _> = [("x".to_owned(), "y".to_owned())].into();
            let _ = rewrite(html, &renames);
        }
    }
}

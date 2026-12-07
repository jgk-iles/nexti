//! Anki's LaTeX tags: `[$]…[/$]` (inline math), `[$$]…[/$$]` (display math)
//! and `[latex]…[/latex]` (a LaTeX document fragment).
//!
//! Anki compiles these to images named after a hash of the source and ships
//! the images with exported decks. Math tags are turned into MathML here
//! instead, so they need no image and follow the theme; anything MathML can't
//! express, and every `[latex]` block, points at the image Anki made.

use math_core::MathDisplay;
use sha1::{Digest, Sha1};

use super::{converter, escape, strip_html};

pub(super) fn render(html: &str, svg: bool) -> String {
    let lower = html.to_ascii_lowercase();
    if !lower.contains("[$") && !lower.contains("[latex]") {
        return html.to_owned();
    }
    let mut out = String::with_capacity(html.len());
    let mut pos = 0;
    while pos < html.len() {
        let next = [
            ("[$$]", "[/$$]", Tag::Display),
            ("[$]", "[/$]", Tag::Inline),
            ("[latex]", "[/latex]", Tag::Latex),
        ]
        .into_iter()
        .filter_map(|(open, close, tag)| {
            lower[pos..].find(open).map(|i| (pos + i, open, close, tag))
        })
        .min_by_key(|(i, ..)| *i);
        let Some((start, open, close, tag)) = next else {
            break;
        };
        let body = start + open.len();
        let Some(len) = lower[body..].find(close) else {
            break;
        };
        out.push_str(&html[pos..start]);
        out.push_str(&convert(&html[body..body + len], tag, svg));
        pos = body + len + close.len();
    }
    out.push_str(&html[pos..]);
    out
}

#[derive(Clone, Copy)]
enum Tag {
    Inline,
    Display,
    Latex,
}

fn convert(source: &str, tag: Tag, svg: bool) -> String {
    let text = latex_text(source);
    let display = match tag {
        Tag::Inline => Some(MathDisplay::Inline),
        Tag::Display => Some(MathDisplay::Block),
        Tag::Latex => None,
    };
    if let Some(display) = display
        && let Ok(r) = converter().convert_with_local_state(text.trim(), display)
    {
        return r.mathml;
    }
    // What Anki hashes to name the image (see rslib/src/latex.rs).
    let hashed = match tag {
        Tag::Inline => format!("${text}$"),
        Tag::Display => format!(r"\begin{{displaymath}}{text}\end{{displaymath}}"),
        Tag::Latex => text,
    };
    let name = format!(
        "latex-{}.{}",
        hex::encode(Sha1::digest(hashed.as_bytes())),
        if svg { "svg" } else { "png" }
    );
    format!(
        r#"<img class=latex alt="{}" src="{name}">"#,
        escape(&hashed)
    )
}

/// Anki turns `<br>` and `<div>` into newlines and drops other tags.
fn latex_text(html: &str) -> String {
    let mut s = html.to_owned();
    for t in ["<br>", "<br/>", "<br />", "<BR>", "<div>", "<DIV>"] {
        s = s.replace(t, "\n");
    }
    strip_html(&s).replace('\u{a0}', " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn math_tags_become_mathml() {
        let out = render("a [$]x^2[/$] b [$$]\\frac{1}{2}[/$$] c", false);
        assert_eq!(out.matches("<math").count(), 2, "{out}");
        assert!(out.contains(r#"display="block""#), "{out}");
        assert!(out.starts_with("a ") && out.ends_with(" c"));
    }

    #[test]
    fn latex_blocks_use_ankis_image_names() {
        // Same name Anki's own tests expect.
        assert_eq!(
            render("a[latex]one<br>and<div>two[/latex]b", false),
            "a<img class=latex alt=\"one\nand\ntwo\" src=\"latex-ef30b3f4141c33a5bf7044b0d1961d3399c05d50.png\">b"
        );
        assert!(
            render("[$]<b>hello</b>&nbsp; world[/$]", true).contains("<math"),
            "simple math still converts"
        );
        for t in ["[$]x", "[latex]", "[$$][/$]"] {
            let _ = render(t, false);
        }
    }
}

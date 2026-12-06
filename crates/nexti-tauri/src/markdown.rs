//! Markdown for the pairing chat: CommonMark plus tables, strikethrough and
//! task lists. Raw HTML from the agent is shown as text, never injected.

use pulldown_cmark::{Event, Options, Parser, html};

pub fn to_html(markdown: &str) -> String {
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let events = Parser::new_ext(markdown, opts).map(|e| match e {
        Event::Html(t) | Event::InlineHtml(t) => Event::Text(t),
        e => e,
    });
    let mut out = String::with_capacity(markdown.len() * 3 / 2);
    html::push_html(&mut out, events);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_markdown_and_escapes_html() {
        let out = to_html("**Bold** and `code`\n\n- one\n- two\n\n<script>alert(1)</script>");
        assert!(out.contains("<strong>Bold</strong>"));
        assert!(out.contains("<code>code</code>"));
        assert!(out.contains("<li>one</li>"));
        assert!(!out.contains("<script>"));
        assert!(out.contains("&lt;script&gt;"));
    }
}

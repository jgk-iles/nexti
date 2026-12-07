//! Agent replies are Markdown. Render the common parts natively: paragraphs,
//! headings, lists, quotes, code, tables, links and inline emphasis. Parsing
//! is by pulldown-cmark; anything unusual falls back to its plain text.

use std::ops::Range;

use gpui::{
    AnyElement, App, Div, FontStyle, FontWeight, HighlightStyle, InteractiveText, IntoElement,
    ParentElement, SharedString, StrikethroughStyle, Styled, StyledText, UnderlineStyle, Window,
    div, px,
};
use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use crate::theme::{MONO_FONT, RADIUS_SM, Theme};

#[derive(Clone, Copy, Default, PartialEq)]
struct Marks {
    bold: bool,
    italic: bool,
    strike: bool,
    code: bool,
    link: bool,
}

/// A run of text with styled ranges and link targets.
#[derive(Default)]
struct Inline {
    text: String,
    marks: Vec<(Range<usize>, Marks)>,
    links: Vec<(Range<usize>, String)>,
}

impl Inline {
    fn push(&mut self, s: &str, marks: Marks) {
        let start = self.text.len();
        self.text.push_str(s);
        if marks != Marks::default() {
            self.marks.push((start..self.text.len(), marks));
        }
    }

    fn is_blank(&self) -> bool {
        self.text.trim().is_empty()
    }
}

enum Block {
    Paragraph {
        inline: Inline,
        quote: bool,
    },
    Heading {
        level: u8,
        inline: Inline,
    },
    Item {
        depth: usize,
        marker: String,
        inline: Inline,
    },
    Code(String),
    Rule,
    Table(Vec<Vec<Inline>>),
}

fn parse(src: &str) -> Vec<Block> {
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut blocks = Vec::new();
    let mut cur = Inline::default();
    let mut marks = Marks::default();
    let mut link_url: Option<(usize, String)> = None;
    // Next number for each open list (None = bullets).
    let mut lists: Vec<Option<u64>> = Vec::new();
    let mut marker: Option<String> = None;
    let mut quote = 0usize;
    let mut code: Option<String> = None;
    let mut table: Option<Vec<Vec<Inline>>> = None;

    // Close the current run of text as a paragraph or list item.
    let flush = |cur: &mut Inline,
                 blocks: &mut Vec<Block>,
                 lists: &[Option<u64>],
                 marker: &mut Option<String>,
                 quote: usize| {
        let inline = std::mem::take(cur);
        if inline.is_blank() {
            return;
        }
        if lists.is_empty() {
            blocks.push(Block::Paragraph {
                inline,
                quote: quote > 0,
            });
        } else {
            blocks.push(Block::Item {
                depth: lists.len() - 1,
                marker: marker.take().unwrap_or_default(),
                inline,
            });
        }
    };

    for event in Parser::new_ext(src, opts) {
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => {}
                Tag::Heading { .. } => flush(&mut cur, &mut blocks, &lists, &mut marker, quote),
                Tag::BlockQuote(_) => quote += 1,
                Tag::CodeBlock(_) => {
                    flush(&mut cur, &mut blocks, &lists, &mut marker, quote);
                    code = Some(String::new());
                }
                Tag::List(start) => {
                    flush(&mut cur, &mut blocks, &lists, &mut marker, quote);
                    lists.push(start);
                }
                Tag::Item => {
                    flush(&mut cur, &mut blocks, &lists, &mut marker, quote);
                    marker = Some(match lists.last_mut() {
                        Some(Some(n)) => {
                            let m = format!("{n}.");
                            *n += 1;
                            m
                        }
                        _ => "•".into(),
                    });
                }
                Tag::Table(_) => {
                    flush(&mut cur, &mut blocks, &lists, &mut marker, quote);
                    table = Some(Vec::new());
                }
                Tag::TableHead | Tag::TableRow => {
                    if let Some(t) = &mut table {
                        t.push(Vec::new());
                    }
                }
                Tag::TableCell => cur = Inline::default(),
                Tag::Emphasis => marks.italic = true,
                Tag::Strong => marks.bold = true,
                Tag::Strikethrough => marks.strike = true,
                Tag::Link { dest_url, .. } => {
                    marks.link = true;
                    link_url = Some((cur.text.len(), dest_url.to_string()));
                }
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Paragraph => {
                    if table.is_none() {
                        flush(&mut cur, &mut blocks, &lists, &mut marker, quote);
                    }
                }
                TagEnd::Heading(level) => {
                    let inline = std::mem::take(&mut cur);
                    let level = match level {
                        HeadingLevel::H1 => 1,
                        HeadingLevel::H2 => 2,
                        _ => 3,
                    };
                    blocks.push(Block::Heading { level, inline });
                }
                TagEnd::BlockQuote(_) => {
                    flush(&mut cur, &mut blocks, &lists, &mut marker, quote);
                    quote = quote.saturating_sub(1);
                }
                TagEnd::CodeBlock => {
                    if let Some(c) = code.take() {
                        blocks.push(Block::Code(c.trim_end_matches('\n').to_owned()));
                    }
                }
                TagEnd::List(_) => {
                    flush(&mut cur, &mut blocks, &lists, &mut marker, quote);
                    lists.pop();
                }
                TagEnd::Item => flush(&mut cur, &mut blocks, &lists, &mut marker, quote),
                TagEnd::TableCell => {
                    let cell = std::mem::take(&mut cur);
                    if let Some(row) = table.as_mut().and_then(|t| t.last_mut()) {
                        row.push(cell);
                    }
                }
                TagEnd::Table => {
                    if let Some(t) = table.take() {
                        blocks.push(Block::Table(t));
                    }
                }
                TagEnd::Emphasis => marks.italic = false,
                TagEnd::Strong => marks.bold = false,
                TagEnd::Strikethrough => marks.strike = false,
                TagEnd::Link => {
                    marks.link = false;
                    if let Some((start, url)) = link_url.take() {
                        cur.links.push((start..cur.text.len(), url));
                    }
                }
                _ => {}
            },
            Event::Text(s) => match &mut code {
                Some(c) => c.push_str(&s),
                None => cur.push(&s, marks),
            },
            Event::Code(s) => cur.push(
                &s,
                Marks {
                    code: true,
                    ..marks
                },
            ),
            Event::Html(s) | Event::InlineHtml(s) => match &mut code {
                Some(c) => c.push_str(&s),
                None => cur.push(&s, marks),
            },
            Event::InlineMath(s) | Event::DisplayMath(s) => cur.push(&s, marks),
            Event::SoftBreak => cur.push(" ", marks),
            Event::HardBreak => cur.push("\n", marks),
            Event::Rule => {
                flush(&mut cur, &mut blocks, &lists, &mut marker, quote);
                blocks.push(Block::Rule);
            }
            Event::TaskListMarker(done) => cur.push(if done { "☑ " } else { "☐ " }, marks),
            Event::FootnoteReference(s) => cur.push(&format!("[{s}]"), marks),
        }
    }
    flush(&mut cur, &mut blocks, &lists, &mut marker, quote);
    blocks
}

fn inline_el(t: &Theme, id: SharedString, inline: Inline) -> AnyElement {
    let mut code_bg = t.text;
    code_bg.a = 0.08;
    let highlights: Vec<(Range<usize>, HighlightStyle)> = inline
        .marks
        .iter()
        .map(|(r, m)| {
            let mut h = HighlightStyle::default();
            if m.bold {
                h.font_weight = Some(FontWeight::SEMIBOLD);
            }
            if m.italic {
                h.font_style = Some(FontStyle::Italic);
            }
            if m.strike {
                h.strikethrough = Some(StrikethroughStyle {
                    thickness: px(1.),
                    color: None,
                });
            }
            if m.code {
                h.background_color = Some(code_bg.into());
            }
            if m.link {
                h.color = Some(t.accent.into());
                h.underline = Some(UnderlineStyle {
                    thickness: px(1.),
                    color: None,
                    wavy: false,
                });
            }
            (r.clone(), h)
        })
        .collect();
    let text = StyledText::new(inline.text).with_highlights(highlights);
    if inline.links.is_empty() {
        return text.into_any_element();
    }
    let (ranges, urls): (Vec<_>, Vec<_>) = inline.links.into_iter().unzip();
    InteractiveText::new(id, text)
        .on_click(ranges, move |i, _: &mut Window, cx: &mut App| {
            cx.open_url(&urls[i])
        })
        .into_any_element()
}

/// Render Markdown as a column of blocks. `id` must be unique in the window
/// (it keys clickable links).
pub fn render(t: &Theme, id: &str, src: &str) -> Div {
    let blocks = parse(src);
    let el = |n: usize, inline: Inline| inline_el(t, format!("{id}-{n}").into(), inline);
    div()
        .flex()
        .flex_col()
        .gap_2()
        .children(blocks.into_iter().enumerate().map(|(n, b)| {
            match b {
                Block::Paragraph { inline, quote } => {
                    let p = div().child(el(n, inline));
                    if quote {
                        p.pl_3()
                            .border_l_2()
                            .border_color(t.line)
                            .text_color(t.muted)
                    } else {
                        p
                    }
                }
                Block::Heading { level, inline } => div()
                    .when_level(level)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(el(n, inline)),
                Block::Item {
                    depth,
                    marker,
                    inline,
                } => div()
                    .flex()
                    .gap_2()
                    .pl(px(depth as f32 * 18.))
                    .child(
                        div()
                            .flex_none()
                            .min_w(px(14.))
                            .text_color(t.muted)
                            .child(marker),
                    )
                    .child(div().flex_1().min_w(px(0.)).child(el(n, inline))),
                Block::Code(code) => div()
                    .px_3()
                    .py_2()
                    .rounded(px(RADIUS_SM))
                    .bg(t.raised)
                    .border_1()
                    .border_color(t.line)
                    .font_family(MONO_FONT)
                    .text_sm()
                    .child(code),
                Block::Rule => div().h(px(1.)).bg(t.line),
                Block::Table(rows) => div()
                    .flex()
                    .flex_col()
                    .border_1()
                    .border_color(t.line)
                    .rounded(px(RADIUS_SM))
                    .text_sm()
                    .children(rows.into_iter().enumerate().map(|(r, row)| {
                        div().flex().when_header(r == 0, t).children(
                            row.into_iter().enumerate().map(|(c, cell)| {
                                div().flex_1().min_w(px(0.)).px_2().py_1().child(inline_el(
                                    t,
                                    format!("{id}-{n}-{r}-{c}").into(),
                                    cell,
                                ))
                            }),
                        )
                    })),
            }
        }))
}

trait BlockStyle: Styled + Sized {
    fn when_level(self, level: u8) -> Self {
        match level {
            1 => self.text_xl(),
            2 => self.text_lg(),
            _ => self,
        }
    }

    fn when_header(self, header: bool, t: &Theme) -> Self {
        if header {
            self.font_weight(FontWeight::SEMIBOLD)
                .bg(t.raised)
                .border_b_1()
                .border_color(t.line)
        } else {
            self.border_b_1().border_color(t.line)
        }
    }
}

impl BlockStyle for Div {}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<String> {
        parse(src)
            .into_iter()
            .map(|b| match b {
                Block::Paragraph { inline, quote } => {
                    format!("{}p:{}", if quote { ">" } else { "" }, inline.text)
                }
                Block::Heading { level, inline } => format!("h{level}:{}", inline.text),
                Block::Item {
                    depth,
                    marker,
                    inline,
                } => format!("{}{marker} {}", "  ".repeat(depth), inline.text),
                Block::Code(c) => format!("code:{c}"),
                Block::Rule => "rule".into(),
                Block::Table(rows) => format!("table:{}x{}", rows.len(), rows[0].len()),
            })
            .collect()
    }

    #[test]
    fn blocks() {
        let src = "## Cards\n\nFive **restaurant** cards, *one* word each:\n\n1. **Quisiera** el pescado\n2. La `propina`\n   - nested\n\n- tight\n- list\n\n> a quote\n\n```\nlet x = 1;\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n---\n";
        assert_eq!(
            kinds(src),
            vec![
                "h2:Cards",
                "p:Five restaurant cards, one word each:",
                "1. Quisiera el pescado",
                "2. La propina",
                "  • nested",
                "• tight",
                "• list",
                ">p:a quote",
                "code:let x = 1;",
                "table:2x2",
                "rule",
            ]
        );
    }

    #[test]
    fn inline_marks_and_links() {
        let blocks = parse("A **bold** and [link](https://x.test) `code`");
        let Block::Paragraph { inline, .. } = &blocks[0] else {
            panic!()
        };
        assert_eq!(inline.text, "A bold and link code");
        assert_eq!(inline.marks[0].0, 2..6);
        assert!(inline.marks[0].1.bold);
        assert_eq!(inline.links, vec![(11..15, "https://x.test".to_owned())]);
        assert!(inline.marks.iter().any(|(r, m)| m.code && *r == (16..20)));
    }

    #[test]
    fn half_streamed_text_is_safe() {
        // Mid-stream replies often end inside an emphasis or a fence.
        assert_eq!(kinds("Some **bold"), vec!["p:Some **bold"]);
        assert_eq!(kinds("```\ncode"), vec!["code:code"]);
    }
}

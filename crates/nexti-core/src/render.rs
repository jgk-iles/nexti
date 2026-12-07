//! Card rendering: Anki-compatible templates to HTML (decision D3: cards are
//! rendered here, in the core, and shown by a webview in each client).
//!
//! Supported template syntax, matching Anki:
//! - `{{Field}}`, with filters applied right to left: `{{text:Field}}`,
//!   `{{furigana:F}}`, `{{kana:F}}`, `{{kanji:F}}`, `{{hint:F}}`, `{{type:F}}`,
//!   `{{cloze:F}}`, `{{cloze-only:F}}`, `{{type:cloze:F}}`, `{{tts en_US:F}}`
//! - sections: `{{#Field}}…{{/Field}}` (shown when non-empty) and
//!   `{{^Field}}…{{/Field}}` (shown when empty)
//! - special fields: `{{FrontSide}}`, `{{Tags}}`, `{{Deck}}`, `{{Subdeck}}`,
//!   `{{Type}}`, `{{Card}}`, `{{CardFlag}}`
//! - cloze deletions `{{c1::text}}`, `{{c1::text::hint}}` and `{{c1,2::text}}`,
//!   nested too, and image occlusion clozes (see `render/occlusion.rs`)
//! - `[sound:file]` becomes a replay button (or a `<video>`), TTS tags become
//!   speak buttons (see `render/av.rs`)
//! - MathJax-style `\(…\)` and `\[…\]`, and Anki's `[$]…[/$]`, become MathML
//!   in Rust, so no MathJax bundle is needed and the card shows in one frame
//!
//! Coverage against Anki is tracked in `docs/anki-note-types.md`.
//!
//! Media references stay relative (`<img src="cat.jpg">`); each client serves
//! the collection's media folder as the page's base URL.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::sync::OnceLock;

use math_core::{LatexToMathML, MathCoreConfig, MathDisplay};

use crate::model::{NoteType, NoteTypeKind};
use crate::typing::{self, AccentRule, TypedGrade, TypingOptions};

mod av;
mod latex;
mod occlusion;

/// Everything a template can refer to for one card.
pub struct CardContext<'a> {
    pub note_type: &'a NoteType,
    pub fields: &'a [String],
    pub tags: &'a [String],
    /// Full deck name ("Japanese::Vocab").
    pub deck: &'a str,
    /// Template index, or cloze number minus one.
    pub ordinal: u16,
    pub flag: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedCard {
    pub question: String,
    pub answer: String,
    pub css: String,
    /// The card asks for a typed answer (`{{type:…}}`): what to mark it
    /// against.
    pub type_answer: Option<TypeAnswer>,
}

/// The expected answer of a `{{type:…}}` field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeAnswer {
    pub expected: String,
    /// `{{type:nc:…}}`: accents are not checked.
    pub ignore_accents: bool,
}

impl RenderedCard {
    /// A card whose question has no visible content should not be studied
    /// (Anki calls these empty cards).
    pub fn is_empty(&self) -> bool {
        is_blank(&self.question)
    }

    /// The answer side with what the learner typed marked in place of the
    /// plain answer box, and the grade. Unchanged when the card has no
    /// `{{type:…}}` field or nothing was typed.
    pub fn answer_with_typed(
        &self,
        typed: &str,
        mut opts: TypingOptions,
    ) -> (String, Option<TypedGrade>) {
        let Some(ta) = &self.type_answer else {
            return (self.answer.clone(), None);
        };
        if ta.ignore_accents {
            opts.accents = AccentRule::Ignore;
        }
        let Some(grade) = typing::grade(&ta.expected, typed, opts) else {
            return (self.answer.clone(), None);
        };
        let plain = type_box(&ta.expected, Side::Answer);
        let answer = match self.answer.find(&plain) {
            Some(at) => format!(
                "{}{}{}",
                &self.answer[..at],
                grade.feedback_html,
                &self.answer[at + plain.len()..]
            ),
            None => self.answer.clone(),
        };
        (answer, Some(grade))
    }
}

pub fn render_card(ctx: &CardContext<'_>) -> RenderedCard {
    let nt = ctx.note_type;
    let template = match nt.kind {
        NoteTypeKind::Cloze => nt.templates.first(),
        NoteTypeKind::Standard => nt.templates.get(ctx.ordinal as usize),
    };
    let Some(template) = template else {
        let msg = error_html(&format!(
            "This card's template ({}) is missing.",
            ctx.ordinal + 1
        ));
        return RenderedCard {
            question: msg.clone(),
            answer: msg,
            css: nt.css.clone(),
            type_answer: None,
        };
    };
    let card_name = match nt.kind {
        NoteTypeKind::Cloze => format!("Cloze {}", ctx.ordinal + 1),
        NoteTypeKind::Standard => template.name.clone(),
    };
    let r = Renderer {
        ctx,
        card_name: &card_name,
        type_answer: RefCell::new(None),
    };
    let question = r.render(&template.front, Side::Question(()), "");
    let answer = r.render(&template.back, Side::Answer, &question);
    RenderedCard {
        question: finish(&question, nt.latex.svg),
        answer: finish(&answer, nt.latex.svg),
        css: nt.css.clone(),
        type_answer: r.type_answer.into_inner(),
    }
}

/// Which card ordinals a note produces: cloze numbers for cloze note types,
/// otherwise every template whose front shows something from the fields.
pub fn card_ordinals(note_type: &NoteType, fields: &[String]) -> Vec<u16> {
    match note_type.kind {
        NoteTypeKind::Cloze => {
            let mut numbers = BTreeSet::new();
            let used = cloze_fields(note_type);
            for (i, f) in fields.iter().enumerate() {
                let name = note_type.fields.get(i).map(|f| f.name.as_str());
                if used.is_empty() || name.is_some_and(|n| used.contains(n)) {
                    cloze_numbers(f, &mut numbers);
                }
            }
            numbers
                .into_iter()
                .filter(|&n| n >= 1)
                .map(|n| (n - 1).min(u16::MAX as u32) as u16)
                .collect()
        }
        NoteTypeKind::Standard => {
            let empty: Vec<String> = vec![String::new(); fields.len()];
            (0..note_type.templates.len() as u16)
                .filter(|&ord| {
                    let ctx = |fields: &[String]| {
                        let c = CardContext {
                            note_type,
                            fields,
                            tags: &[],
                            deck: "",
                            ordinal: ord,
                            flag: 0,
                        };
                        render_card(&c).question
                    };
                    let with = ctx(fields);
                    !is_blank(&with) && with != ctx(&empty)
                })
                .collect()
        }
    }
}

/// Names of the fields a cloze note type's front template uses with a
/// `cloze` filter (Anki only makes cards from clozes in those fields).
fn cloze_fields(note_type: &NoteType) -> BTreeSet<&str> {
    let mut used = BTreeSet::new();
    for t in note_type.templates.iter().take(1) {
        for token in tokenize(&t.front) {
            if let Token::Field(tag) = token {
                let mut parts: Vec<&str> = tag.split(':').map(str::trim).collect();
                let name = parts.pop().unwrap_or_default();
                if parts.contains(&"cloze") {
                    used.insert(name);
                }
            }
        }
    }
    used
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Question(()),
    Answer,
}

struct Renderer<'a> {
    ctx: &'a CardContext<'a>,
    card_name: &'a str,
    /// Set while rendering the answer side's `{{type:…}}` field.
    type_answer: RefCell<Option<TypeAnswer>>,
}

impl Renderer<'_> {
    fn render(&self, template: &str, side: Side, front: &str) -> String {
        let tokens = tokenize(template);
        let mut out = String::new();
        self.render_tokens(&tokens, side, front, &mut out);
        out
    }

    fn render_tokens(&self, tokens: &[Token<'_>], side: Side, front: &str, out: &mut String) {
        let mut i = 0;
        while i < tokens.len() {
            match &tokens[i] {
                Token::Text(t) => out.push_str(t),
                Token::Field(tag) => out.push_str(&self.field(tag, side, front)),
                Token::Open { name, inverted } => {
                    let end = matching_close(tokens, i, name);
                    let shown = !self.is_empty_field(name) ^ inverted;
                    if shown {
                        self.render_tokens(&tokens[i + 1..end], side, front, out);
                    }
                    i = end;
                }
                Token::Close(_) => {} // stray close: ignore, as Anki does
            }
            i += 1;
        }
    }

    fn lookup(&self, name: &str) -> Option<String> {
        let nt = self.ctx.note_type;
        if let Some(idx) = nt.fields.iter().position(|f| f.name == name) {
            return Some(self.ctx.fields.get(idx).cloned().unwrap_or_default());
        }
        Some(match name {
            "Tags" => self.ctx.tags.join(" "),
            "Deck" => self.ctx.deck.to_owned(),
            "Subdeck" => self.ctx.deck.rsplit("::").next().unwrap_or("").to_owned(),
            "Type" => nt.name.clone(),
            "Card" => self.card_name.to_owned(),
            "CardFlag" => match self.ctx.flag {
                0 => String::new(),
                n => format!("flag{n}"),
            },
            _ => return None,
        })
    }

    fn is_empty_field(&self, name: &str) -> bool {
        self.lookup(name).is_none_or(|v| is_blank(&v))
    }

    fn type_field(&self, expected: &str, side: Side, ignore_accents: bool) -> String {
        if side == Side::Answer {
            self.type_answer.replace(Some(TypeAnswer {
                expected: expected.to_owned(),
                ignore_accents,
            }));
        }
        type_box(expected, side)
    }

    fn field(&self, tag: &str, side: Side, front: &str) -> String {
        let mut parts: Vec<&str> = tag.split(':').map(str::trim).collect();
        let name = parts.pop().unwrap_or_default();
        if name == "FrontSide" && parts.is_empty() {
            // Sounds from the question are not replayed when the answer shows.
            return av::mark_front_side(front);
        }
        let Some(mut value) = self.lookup(name) else {
            return error_html(&format!("Unknown field: {name}"));
        };
        // `type:cloze:Text` is one filter in Anki.
        if parts.len() >= 2 && parts[parts.len() - 2] == "type" && parts[parts.len() - 1] == "cloze"
        {
            parts.truncate(parts.len() - 2);
            let expected = cloze_answer_text(&value, self.ctx.ordinal as u32 + 1);
            value = self.type_field(&expected, side, false);
        }
        for filter in parts.iter().rev() {
            value = match *filter {
                "text" => strip_html(&value),
                "cloze" => cloze(&value, self.ctx.ordinal as u32 + 1, side),
                "cloze-only" => cloze_only(&value, self.ctx.ordinal as u32 + 1, side),
                "furigana" => furigana(&value, Ruby::Both),
                "kana" => furigana(&value, Ruby::Reading),
                "kanji" => furigana(&value, Ruby::Base),
                "hint" => hint(&value, name),
                "type" => {
                    // `type:nc:Field` (no combining marks): accents don't count.
                    let nc = parts.first() == Some(&"nc") || parts.get(1) == Some(&"nc");
                    self.type_field(&strip_html(&value), side, nc)
                }
                f if f.starts_with("tts ") => av::tts_tag(&f[4..], &value),
                // Unknown filters (add-on ones) are skipped, keeping the value.
                _ => value,
            };
        }
        value
    }
}

#[derive(Debug, PartialEq)]
enum Token<'a> {
    Text(&'a str),
    Field(&'a str),
    Open { name: &'a str, inverted: bool },
    Close(&'a str),
}

fn tokenize(template: &str) -> Vec<Token<'_>> {
    let mut tokens = Vec::new();
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        let Some(len) = rest[start + 2..].find("}}") else {
            break;
        };
        if start > 0 {
            tokens.push(Token::Text(&rest[..start]));
        }
        let inner = rest[start + 2..start + 2 + len].trim();
        tokens.push(if let Some(n) = inner.strip_prefix('#') {
            Token::Open {
                name: n.trim(),
                inverted: false,
            }
        } else if let Some(n) = inner.strip_prefix('^') {
            Token::Open {
                name: n.trim(),
                inverted: true,
            }
        } else if let Some(n) = inner.strip_prefix('/') {
            Token::Close(n.trim())
        } else {
            Token::Field(inner)
        });
        rest = &rest[start + 2 + len + 2..];
    }
    if !rest.is_empty() {
        tokens.push(Token::Text(rest));
    }
    tokens
}

/// Index of the close matching the open at `open`, or the end.
fn matching_close(tokens: &[Token<'_>], open: usize, name: &str) -> usize {
    let mut depth = 0;
    for (i, t) in tokens.iter().enumerate().skip(open + 1) {
        match t {
            Token::Open { name: n, .. } if *n == name => depth += 1,
            Token::Close(n) if *n == name => {
                if depth == 0 {
                    return i;
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    tokens.len()
}

// ---- cloze -------------------------------------------------------------

#[derive(Debug)]
enum ClozeNode {
    Text(String),
    Cloze {
        /// One cloze can belong to several cards: `{{c1,2::…}}`.
        numbers: Vec<u32>,
        children: Vec<ClozeNode>,
        hint: Option<String>,
    },
}

/// `1,2` style list after `{{c`, deduplicated and sorted.
fn parse_cloze_numbers(s: &str) -> Option<Vec<u32>> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit() || b == b',') {
        return None;
    }
    let set: BTreeSet<u32> = s.split(',').filter_map(|n| n.parse().ok()).collect();
    (!set.is_empty()).then(|| set.into_iter().collect())
}

fn numbers_attr(numbers: &[u32]) -> String {
    numbers
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

/// Parse `{{cN::…::hint}}` and `{{cN,M::…}}` deletions, allowing nesting.
fn parse_cloze(text: &str) -> Vec<ClozeNode> {
    fn parse(
        s: &str,
        pos: &mut usize,
        nested: bool,
        depth: usize,
    ) -> (Vec<ClozeNode>, Option<String>) {
        let mut nodes = Vec::new();
        let mut buf = String::new();
        let mut hint = None;
        while *pos < s.len() {
            let rest = &s[*pos..];
            if depth < 10
                && let Some(after) = rest.strip_prefix("{{c")
                && let Some(list_len) = after.find("::")
                && let Some(numbers) = parse_cloze_numbers(&after[..list_len])
            {
                if !buf.is_empty() {
                    nodes.push(ClozeNode::Text(std::mem::take(&mut buf)));
                }
                *pos += 3 + list_len + 2;
                let (children, h) = parse(s, pos, true, depth + 1);
                nodes.push(ClozeNode::Cloze {
                    numbers,
                    children,
                    hint: h,
                });
                continue;
            }
            if nested {
                if rest.starts_with("}}") {
                    *pos += 2;
                    break;
                }
                let is_occlusion = nodes.is_empty() && buf.starts_with("image-occlusion:");
                if hint.is_none() && !is_occlusion && rest.starts_with("::") {
                    // Hint runs to the closing braces.
                    let end = rest[2..].find("}}").map(|e| e + 2).unwrap_or(rest.len());
                    hint = Some(rest[2..end].to_owned());
                    *pos += end;
                    continue;
                }
            }
            let ch = rest.chars().next().expect("non-empty");
            buf.push(ch);
            *pos += ch.len_utf8();
        }
        if !buf.is_empty() {
            nodes.push(ClozeNode::Text(buf));
        }
        (nodes, hint)
    }
    let mut pos = 0;
    parse(text, &mut pos, false, 0).0
}

fn cloze_numbers(text: &str, out: &mut BTreeSet<u32>) {
    fn walk(nodes: &[ClozeNode], out: &mut BTreeSet<u32>) {
        for n in nodes {
            if let ClozeNode::Cloze {
                numbers, children, ..
            } = n
            {
                out.extend(numbers.iter().copied());
                walk(children, out);
            }
        }
    }
    walk(&parse_cloze(text), out);
}

/// The shape spec of an image occlusion cloze (`image-occlusion:rect:…`).
fn occlusion_spec(children: &[ClozeNode]) -> Option<&str> {
    match children {
        [ClozeNode::Text(t)] => t.strip_prefix("image-occlusion:"),
        _ => None,
    }
}

fn cloze(text: &str, active: u32, side: Side) -> String {
    fn walk(nodes: &[ClozeNode], active: u32, side: Side, out: &mut String) {
        for n in nodes {
            match n {
                ClozeNode::Text(t) => out.push_str(t),
                ClozeNode::Cloze {
                    numbers,
                    children,
                    hint,
                } => {
                    let is_active = numbers.contains(&active);
                    let ords = numbers_attr(numbers);
                    if let Some(spec) = occlusion_spec(children) {
                        out.push_str(&occlusion::cloze_div(spec, &ords, is_active, side));
                        continue;
                    }
                    let mut inner = String::new();
                    walk(children, active, side, &mut inner);
                    match (is_active, side) {
                        (true, Side::Question(())) => {
                            let shown = hint.as_deref().unwrap_or("...");
                            out.push_str(&format!(
                                r#"<span class="cloze" data-cloze="{}" data-ordinal="{ords}">[{shown}]</span>"#,
                                escape(&inner)
                            ));
                        }
                        (true, Side::Answer) => out.push_str(&format!(
                            r#"<span class="cloze" data-ordinal="{ords}">{inner}</span>"#
                        )),
                        (false, _) => out.push_str(&format!(
                            r#"<span class="cloze-inactive" data-ordinal="{ords}">{inner}</span>"#
                        )),
                    }
                }
            }
        }
    }
    let nodes = parse_cloze(text);
    let mut has_active = BTreeSet::new();
    cloze_numbers(text, &mut has_active);
    if !has_active.contains(&active) {
        // Anki shows nothing for a cloze card whose number is gone.
        return String::new();
    }
    let mut out = String::new();
    walk(&nodes, active, side, &mut out);
    out
}

/// `{{cloze-only:Field}}`: just the active deletions, comma separated (the
/// hint or `...` on the question side, the text on the answer side).
fn cloze_only(text: &str, active: u32, side: Side) -> String {
    fn walk(nodes: &[ClozeNode], active: u32, side: Side, out: &mut Vec<String>) {
        for n in nodes {
            if let ClozeNode::Cloze {
                numbers,
                children,
                hint,
            } = n
            {
                if numbers.contains(&active) && occlusion_spec(children).is_none() {
                    out.push(match side {
                        Side::Question(()) => hint.clone().unwrap_or_else(|| "...".into()),
                        Side::Answer => plain_cloze_text(children),
                    });
                }
                walk(children, active, side, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(&parse_cloze(text), active, side, &mut out);
    out.join(", ")
}

/// A cloze's text with any nested deletions revealed.
fn plain_cloze_text(nodes: &[ClozeNode]) -> String {
    let mut out = String::new();
    for n in nodes {
        match n {
            ClozeNode::Text(t) => out.push_str(t),
            ClozeNode::Cloze { children, .. } => out.push_str(&plain_cloze_text(children)),
        }
    }
    out
}

/// The text of the active cloze, for `{{type:cloze:…}}`.
fn cloze_answer_text(text: &str, active: u32) -> String {
    fn walk(nodes: &[ClozeNode], active: u32, inside: bool, out: &mut Vec<String>) {
        for n in nodes {
            match n {
                ClozeNode::Text(t) if inside => out.push(t.clone()),
                ClozeNode::Text(_) => {}
                ClozeNode::Cloze {
                    numbers, children, ..
                } => walk(children, active, inside || numbers.contains(&active), out),
            }
        }
    }
    let mut out = Vec::new();
    walk(&parse_cloze(text), active, false, &mut out);
    strip_html(&out.join(""))
}

// ---- other filters -----------------------------------------------------

#[derive(Clone, Copy)]
enum Ruby {
    Both,
    Reading,
    Base,
}

/// Anki's furigana syntax: `漢字[かんじ]`, where the base runs back to the
/// previous space (which is dropped).
fn furigana(text: &str, mode: Ruby) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        let Some(close_rel) = rest[open..].find(']') else {
            break;
        };
        let close = open + close_rel;
        let before = &rest[..open];
        let base_start = before.rfind([' ', '>']).map(|i| i + 1).unwrap_or(0);
        let mut prefix = &before[..base_start];
        if prefix.ends_with(' ') {
            prefix = &prefix[..prefix.len() - 1];
        }
        let base = &before[base_start..];
        let reading = &rest[open + 1..close];
        out.push_str(prefix);
        if reading.starts_with("sound:") || base.is_empty() {
            out.push_str(&rest[base_start..=close]);
        } else {
            match mode {
                Ruby::Both => {
                    out.push_str(&format!("<ruby><rb>{base}</rb><rt>{reading}</rt></ruby>"))
                }
                Ruby::Reading => out.push_str(reading),
                Ruby::Base => out.push_str(base),
            }
        }
        rest = &rest[close + 1..];
    }
    out.push_str(rest);
    out
}

fn hint(value: &str, name: &str) -> String {
    if is_blank(value) {
        return String::new();
    }
    format!(
        r##"<a class="hint" href="#" onclick="this.style.display='none';this.nextElementSibling.style.display='block';return false;">Show {}</a><div class="hint" style="display:none">{value}</div>"##,
        escape(name)
    )
}

fn type_box(expected: &str, side: Side) -> String {
    match side {
        Side::Question(()) => r#"<input type="text" id="typeans" autocomplete="off">"#.into(),
        Side::Answer => format!(r#"<code id="typeans">{}</code>"#, escape(expected)),
    }
}

// ---- post-processing ---------------------------------------------------

/// Media, TTS, LaTeX and image occlusion, applied once to the whole
/// rendered side.
fn finish(html: &str, svg_latex: bool) -> String {
    let html = latex::render(html, svg_latex);
    let html = av::render(&html);
    let html = occlusion::render(&html);
    latex_to_mathml(&html)
}

fn converter() -> &'static LatexToMathML {
    static C: OnceLock<LatexToMathML> = OnceLock::new();
    C.get_or_init(|| {
        let config = MathCoreConfig {
            ignore_unknown_commands: true,
            ..Default::default()
        };
        LatexToMathML::new(config, vec![]).expect("no custom macros")
    })
}

/// Replace `\(…\)` (inline) and `\[…\]` (block) with MathML. Expressions
/// that fail to convert are left as written.
fn latex_to_mathml(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    loop {
        let inline = rest.find("\\(");
        let block = rest.find("\\[");
        let (start, open_close, display) = match (inline, block) {
            (Some(i), Some(b)) if b < i => (b, ("\\[", "\\]"), MathDisplay::Block),
            (Some(i), _) => (i, ("\\(", "\\)"), MathDisplay::Inline),
            (None, Some(b)) => (b, ("\\[", "\\]"), MathDisplay::Block),
            (None, None) => break,
        };
        let body_start = start + open_close.0.len();
        let Some(len) = rest[body_start..].find(open_close.1) else {
            break;
        };
        out.push_str(&rest[..start]);
        let latex = unescape(&rest[body_start..body_start + len]);
        match converter().convert_with_local_state(&latex, display) {
            Ok(r) => out.push_str(&r.mathml),
            Err(_) => out.push_str(&rest[start..body_start + len + open_close.1.len()]),
        }
        rest = &rest[body_start + len + open_close.1.len()..];
    }
    out.push_str(rest);
    out
}

// ---- helpers -----------------------------------------------------------

/// True when a note type's CSS is Anki's untouched default (Basic or Cloze,
/// old or new) or empty. Clients may then use their own theme-aware card style; any
/// customised CSS is shown as the deck author wrote it.
pub fn is_stock_css(css: &str) -> bool {
    const STOCK_RULES: &[&str] = &[
        ".card{font-family:arial;font-size:20px;text-align:center;color:black;background-color:white}",
        ".card{font-family:arial;font-size:20px;line-height:1.5;text-align:center;color:black;background-color:white}",
        ".cloze{font-weight:bold;color:blue}",
        ".nightMode.cloze{color:lightblue}",
    ];
    let mut rest: String = css.chars().filter(|c| !c.is_whitespace()).collect();
    rest = rest.replace(";}", "}");
    for rule in STOCK_RULES {
        rest = rest.replace(rule, "");
    }
    rest.is_empty()
}

/// True when HTML has no visible text and no media.
pub fn is_blank(html: &str) -> bool {
    let lower = html.to_ascii_lowercase();
    if [
        "<img", "<video", "<audio", "<svg", "<math", "[sound:", "<input", "<object",
    ]
    .iter()
    .any(|t| lower.contains(t))
    {
        return false;
    }
    strip_html(html)
        .chars()
        .all(|c| c.is_whitespace() || c == '\u{a0}')
}

/// Remove tags and decode the common entities.
pub fn strip_html(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    let mut skip_until: Option<&str> = None;
    let lower = html.to_ascii_lowercase();
    let mut i = 0;
    while i < html.len() {
        if let Some(end) = skip_until {
            match lower[i..].find(end) {
                Some(e) => {
                    i += e + end.len();
                    skip_until = None;
                    continue;
                }
                None => break,
            }
        }
        let ch = html[i..].chars().next().expect("in bounds");
        if !in_tag && ch == '<' {
            if lower[i..].starts_with("<style") {
                skip_until = Some("</style>");
            } else if lower[i..].starts_with("<script") {
                skip_until = Some("</script>");
            } else {
                in_tag = true;
            }
        } else if in_tag && ch == '>' {
            in_tag = false;
        } else if !in_tag {
            out.push(ch);
        }
        i += ch.len_utf8();
    }
    unescape(&out)
}

fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_owned();
    }
    s.replace("&nbsp;", "\u{a0}")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn error_html(msg: &str) -> String {
    format!(r#"<div class="nexti-error">{}</div>"#, escape(msg))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::*;

    fn note_type(kind: NoteTypeKind, fields: &[&str], templates: &[(&str, &str)]) -> NoteType {
        NoteType {
            id: NoteTypeId::new(),
            name: "Test".into(),
            kind,
            fields: fields.iter().map(|f| FieldDef::named(*f)).collect(),
            templates: templates
                .iter()
                .enumerate()
                .map(|(i, (f, b))| CardTemplate {
                    name: format!("Card {}", i + 1),
                    front: (*f).into(),
                    back: (*b).into(),
                    browser_front: String::new(),
                    browser_back: String::new(),
                    target_deck: None,
                })
                .collect(),
            css: ".card {}".into(),
            sort_field: 0,
            latex: LatexConfig::default(),
        }
    }

    fn render(nt: &NoteType, fields: &[&str], ordinal: u16) -> RenderedCard {
        let fields: Vec<String> = fields.iter().map(|f| (*f).into()).collect();
        render_card(&CardContext {
            note_type: nt,
            fields: &fields,
            tags: &["a".into(), "b::c".into()],
            deck: "Japanese::Vocab",
            ordinal,
            flag: 0,
        })
    }

    #[test]
    fn basic_fields_and_front_side() {
        let nt = note_type(
            NoteTypeKind::Standard,
            &["Front", "Back"],
            &[("{{Front}}", "{{FrontSide}}<hr id=answer>{{Back}}")],
        );
        let c = render(&nt, &["Q <b>x</b>", "A"], 0);
        assert_eq!(c.question, "Q <b>x</b>");
        assert_eq!(c.answer, "Q <b>x</b><hr id=answer>A");
    }

    #[test]
    fn sections_and_specials() {
        let nt = note_type(
            NoteTypeKind::Standard,
            &["Word", "Extra"],
            &[(
                "{{Word}}{{#Extra}} ({{Extra}}){{/Extra}}{{^Extra}} -{{/Extra}} [{{Deck}}|{{Subdeck}}|{{Tags}}|{{Card}}|{{Type}}]",
                "{{ Word }}",
            )],
        );
        assert_eq!(
            render(&nt, &["猫", "neko"], 0).question,
            "猫 (neko) [Japanese::Vocab|Vocab|a b::c|Card 1|Test]"
        );
        assert_eq!(
            render(&nt, &["猫", "<br>"], 0).question,
            "猫 - [Japanese::Vocab|Vocab|a b::c|Card 1|Test]"
        );
        assert_eq!(render(&nt, &["猫", ""], 0).answer, "猫");
    }

    #[test]
    fn unknown_field_is_visible_error() {
        let nt = note_type(NoteTypeKind::Standard, &["Front"], &[("{{Nope}}", "")]);
        assert!(
            render(&nt, &["x"], 0)
                .question
                .contains("Unknown field: Nope")
        );
    }

    #[test]
    fn cloze_question_and_answer() {
        let nt = note_type(
            NoteTypeKind::Cloze,
            &["Text", "Extra"],
            &[("{{cloze:Text}}", "{{cloze:Text}}<br>{{Extra}}")],
        );
        let text = "{{c1::Mitochondria}} are the {{c2::powerhouse::role}} of the cell";
        let c1 = render(&nt, &[text, "x"], 0);
        assert_eq!(
            c1.question,
            r#"<span class="cloze" data-cloze="Mitochondria" data-ordinal="1">[...]</span> are the <span class="cloze-inactive" data-ordinal="2">powerhouse</span> of the cell"#
        );
        assert!(
            c1.answer
                .starts_with(r#"<span class="cloze" data-ordinal="1">Mitochondria</span>"#)
        );
        let c2 = render(&nt, &[text, "x"], 1);
        assert!(c2.question.contains(r#"data-ordinal="2">[role]</span>"#));
        // Card 3 does not exist.
        assert!(render(&nt, &[text, "x"], 2).is_empty());
        assert_eq!(card_ordinals(&nt, &[text.into(), String::new()]), [0, 1]);
    }

    #[test]
    fn nested_cloze() {
        let nt = note_type(
            NoteTypeKind::Cloze,
            &["Text"],
            &[("{{cloze:Text}}", "{{cloze:Text}}")],
        );
        let text = "{{c1::outer {{c2::inner}} end}}";
        let c2 = render(&nt, &[text], 1);
        assert_eq!(
            c2.question,
            r#"<span class="cloze-inactive" data-ordinal="1">outer <span class="cloze" data-cloze="inner" data-ordinal="2">[...]</span> end</span>"#
        );
        assert_eq!(card_ordinals(&nt, &[text.into()]), [0, 1]);
    }

    #[test]
    fn multi_card_clozes_and_cloze_only() {
        let nt = note_type(
            NoteTypeKind::Cloze,
            &["Text", "Extra"],
            &[(
                "{{cloze:Text}}|{{cloze-only:Text}}",
                "{{cloze:Text}}|{{cloze-only:Text}}",
            )],
        );
        let text = "{{c1,3::Paris}} is in {{c2::France::country}}";
        // Clozes in Extra are not used by the template, so make no cards.
        assert_eq!(
            card_ordinals(&nt, &[text.into(), "{{c9::x}}".into()]),
            [0, 1, 2]
        );
        let c3 = render(&nt, &[text, ""], 2);
        assert!(
            c3.question.starts_with(
                r#"<span class="cloze" data-cloze="Paris" data-ordinal="1,3">[...]</span>"#
            ),
            "{}",
            c3.question
        );
        assert!(c3.question.ends_with("|..."), "{}", c3.question);
        assert!(c3.answer.ends_with("|Paris"), "{}", c3.answer);
        let c2 = render(&nt, &[text, ""], 1);
        assert!(c2.question.ends_with("|country"), "{}", c2.question);
        assert_eq!(cloze_answer_text(text, 3), "Paris");
    }

    #[test]
    fn image_occlusion_cards() {
        // Anki's stock Image Occlusion templates, abridged.
        let front = r#"{{#Header}}<div>{{Header}}</div>{{/Header}}
<div style="display: none">{{cloze:Occlusion}}</div>
<div id="err"></div>
<div id="image-occlusion-container">
    {{Image}}
    <canvas id="image-occlusion-canvas"></canvas>
</div>
<script>
try { anki.imageOcclusion.setup(); } catch (exc) { document.getElementById("err").innerHTML = `${exc}`; }
</script>"#;
        let back = format!(
            "{front}\n<div><button id=\"toggle\">Toggle Masks</button></div>\n{{{{#Back Extra}}}}<div>{{{{Back Extra}}}}</div>{{{{/Back Extra}}}}"
        );
        let nt = note_type(
            NoteTypeKind::Cloze,
            &["Occlusion", "Image", "Header", "Back Extra", "Comments"],
            &[(front, &back)],
        );
        let occ = "{{c1::image-occlusion:rect:left=.1:top=.2:width=.3:height=.4:oi=1}}{{c2::image-occlusion:ellipse:left=.5:top=.5:rx=.1:ry=.1:oi=1}}";
        let fields = [occ, r#"<img src="heart.png">"#, "Heart", "", ""];
        let owned: Vec<String> = fields.iter().map(|f| (*f).into()).collect();
        assert_eq!(card_ordinals(&nt, &owned), [0, 1]);
        let c1 = render(&nt, &fields, 0);
        assert!(
            c1.question.contains(r#"<svg class="nx-io""#),
            "{}",
            c1.question
        );
        assert!(c1.question.contains("<rect"), "{}", c1.question);
        assert!(c1.question.contains("<ellipse"), "{}", c1.question);
        assert!(!c1.question.contains("<canvas"));
        assert!(c1.answer.contains("nx-io-highlight"), "{}", c1.answer);
        assert!(c1.answer.contains("Toggle Masks"));
    }

    #[test]
    fn tts_filter_and_front_side_audio() {
        let nt = note_type(
            NoteTypeKind::Standard,
            &["Word", "Audio"],
            &[(
                "{{tts ja_JP:Word}}{{Audio}}",
                "{{FrontSide}}<hr id=answer>{{Audio}}",
            )],
        );
        let c = render(&nt, &["猫", "[sound:neko.mp3]"], 0);
        assert!(
            c.question.contains(r#"data-tts-text="猫""#),
            "{}",
            c.question
        );
        assert!(
            c.question
                .contains(r#"data-sound="neko.mp3" data-autoplay="1""#)
        );
        // The answer replays only what is new on the answer side.
        assert_eq!(
            c.answer.matches(r#"data-autoplay="0""#).count(),
            2,
            "{}",
            c.answer
        );
        assert_eq!(
            c.answer.matches(r#"data-autoplay="1""#).count(),
            1,
            "{}",
            c.answer
        );
    }

    #[test]
    fn furigana_filters() {
        assert_eq!(
            furigana("日本語[にほんご] です", Ruby::Both),
            "<ruby><rb>日本語</rb><rt>にほんご</rt></ruby> です"
        );
        assert_eq!(
            furigana("私 猫[ねこ]", Ruby::Both),
            "私<ruby><rb>猫</rb><rt>ねこ</rt></ruby>"
        );
        assert_eq!(furigana("猫[ねこ]", Ruby::Reading), "ねこ");
        assert_eq!(furigana("猫[ねこ]", Ruby::Base), "猫");
        assert_eq!(furigana("[sound:a.mp3]", Ruby::Both), "[sound:a.mp3]");
    }

    #[test]
    fn sound_and_math() {
        let nt = note_type(NoteTypeKind::Standard, &["F"], &[("{{F}}", "{{F}}")]);
        let c = render(&nt, &[r"[sound:neko.mp3] \(e^{i\pi} + 1 = 0\) \[x^2\]"], 0);
        assert!(
            c.question.contains(r#"data-sound="neko.mp3""#),
            "{}",
            c.question
        );
        assert!(c.question.contains("<math"), "{}", c.question);
        assert!(c.question.contains(r#"display="block""#), "{}", c.question);
        assert!(!c.question.contains(r"\("));
    }

    #[test]
    fn text_hint_and_type_filters() {
        let nt = note_type(
            NoteTypeKind::Standard,
            &["F", "B"],
            &[("{{text:F}} {{hint:B}} {{type:B}}", "{{type:B}}")],
        );
        let c = render(&nt, &["<b>bold</b>", "cat"], 0);
        assert!(c.question.starts_with("bold <a class=\"hint\""));
        assert!(c.question.contains("Show B"));
        assert!(c.question.contains(r#"<input type="text" id="typeans""#));
        assert_eq!(c.answer, r#"<code id="typeans">cat</code>"#);
    }

    #[test]
    fn typed_answers_are_marked_in_place() {
        let nt = note_type(
            NoteTypeKind::Standard,
            &["F", "B"],
            &[("{{F}} {{type:B}}", "{{F}}<hr>{{type:B}}<div>after</div>")],
        );
        let c = render(&nt, &["song", "canción"], 0);
        let ta = c.type_answer.clone().unwrap();
        assert_eq!(ta.expected, "canción");
        assert!(!ta.ignore_accents);
        let (html, grade) = c.answer_with_typed("cancion", TypingOptions::default());
        let grade = grade.unwrap();
        assert_eq!(grade.verdict, typing::Verdict::Accent);
        assert!(html.starts_with("song<hr><style>"));
        assert!(html.ends_with("</div><div>after</div>"));
        assert!(!html.contains(r#"<code id="typeans">"#));
        // Nothing typed: the plain answer, as before.
        let (html, grade) = c.answer_with_typed("  ", TypingOptions::default());
        assert_eq!(html, c.answer);
        assert!(grade.is_none());
    }

    #[test]
    fn typed_cloze_and_no_accent_filter() {
        let nt = note_type(
            NoteTypeKind::Cloze,
            &["Text"],
            &[(
                "{{cloze:Text}}{{type:cloze:Text}}",
                "{{cloze:Text}}{{type:cloze:Text}}",
            )],
        );
        let c = render(&nt, &["Yo {{c1::hablo}} español"], 0);
        assert_eq!(c.type_answer.unwrap().expected, "hablo");

        let nt = note_type(
            NoteTypeKind::Standard,
            &["F", "B"],
            &[("{{type:nc:B}}", "{{type:nc:B}}")],
        );
        let c = render(&nt, &["", "canción"], 0);
        assert!(c.type_answer.as_ref().unwrap().ignore_accents);
        let (_, g) = c.answer_with_typed("cancion", TypingOptions::default());
        assert_eq!(g.unwrap().verdict, typing::Verdict::Correct);
        // No type field: no grade.
        let nt = note_type(NoteTypeKind::Standard, &["F"], &[("{{F}}", "{{F}}")]);
        let c = render(&nt, &["x"], 0);
        assert!(c.type_answer.is_none());
        assert!(
            c.answer_with_typed("x", TypingOptions::default())
                .1
                .is_none()
        );
    }

    #[test]
    fn card_generation_for_standard_types() {
        let nt = note_type(
            NoteTypeKind::Standard,
            &["Front", "Back", "Add Reverse"],
            &[
                ("{{Front}}", "{{Back}}"),
                ("{{#Add Reverse}}{{Back}}{{/Add Reverse}}", "{{Front}}"),
            ],
        );
        let f = |a: &str, b: &str, c: &str| vec![a.to_owned(), b.to_owned(), c.to_owned()];
        assert_eq!(card_ordinals(&nt, &f("q", "a", "")), [0]);
        assert_eq!(card_ordinals(&nt, &f("q", "a", "y")), [0, 1]);
        assert!(card_ordinals(&nt, &f("", "a", "")).is_empty());
    }

    #[test]
    fn blank_detection() {
        assert!(is_blank(" <br> &nbsp; <div></div>"));
        assert!(!is_blank("<img src=x>"));
        assert!(!is_blank("x"));
        assert_eq!(
            strip_html("a<style>.x{}</style>b<script>1<2</script>c &amp; d"),
            "abc & d"
        );
    }

    #[test]
    fn malformed_templates_do_not_panic() {
        let nt = note_type(
            NoteTypeKind::Cloze,
            &["Text"],
            &[("{{#Text}}{{cloze:Text}} {{ {{/Nope}} {{", "{{c1::")],
        );
        for t in [
            "{{c1::",
            "{{c1::a::",
            "{{c::x}}",
            "{{c1::a}}}}",
            "[x",
            "\\(",
            "日本[",
            "[sound:",
        ] {
            let _ = render(&nt, &[t], 0);
            let _ = card_ordinals(&nt, &[t.into()]);
        }
    }

    #[test]
    fn recognises_stock_css_only() {
        let basic = ".card {\n    font-family: arial;\n    font-size: 20px;\n    text-align: center;\n    color: black;\n    background-color: white;\n}\n";
        let new_cloze = ".card {\n    font-family: arial;\n    font-size: 20px;\n    line-height: 1.5;\n    text-align: center;\n    color: black;\n    background-color: white;\n}\n.cloze {\n    font-weight: bold;\n    color: blue;\n}\n.nightMode .cloze {\n    color: lightblue;\n}\n";
        assert!(is_stock_css(basic));
        assert!(is_stock_css(new_cloze));
        assert!(!is_stock_css(&format!("{basic}.jp {{ font-size: 40px }}")));
        assert!(!is_stock_css(".card { font-family: Georgia; }"));
        assert!(is_stock_css(""), "no CSS at all also gets the client style");
    }
}

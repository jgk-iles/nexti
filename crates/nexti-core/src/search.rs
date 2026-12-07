//! Anki-style search syntax (M3.1): parse a query into a tree that the store
//! evaluates against cards. Same syntax for the browser, REST, MCP and agents.
//!
//! Supported, as in Anki:
//! - words are ANDed; `or` (or `OR`) between terms; `-term` negates;
//!   `( … )` groups; `"quoted text"` keeps spaces
//! - plain text matches anywhere in a note's fields (case-insensitive), with
//!   `*` (any run) and `_` (one character) wildcards; `\*` `\_` are literal
//! - `field:value` matches a whole field (`front:dog`, `front:*dog*`)
//! - `deck:Name` (with subdecks; `deck:Name -deck:Name::*` excludes them),
//!   `tag:name` (with child tags), `note:Type`, `card:1` or `card:Template`
//! - `is:new|learn|review|due|suspended|buried|leech|marked`
//!   (`marked` = tag `marked`; `leech` = tag `leech`)
//! - `flag:0..7`
//! - `prop:ivl>=10`, `prop:due<=1`, `prop:reps>5`, `prop:lapses>3`,
//!   `prop:s>30` (FSRS stability), `prop:d>0.5` (difficulty), `prop:r<0.9`
//!   (retrievability now)
//! - `rated:N` / `rated:N:1..4` (answered in the last N days),
//!   `added:N`, `edited:N`, `introduced:N`
//! - `nid:id,id`, `cid:id,id`
//! - `re:regex` over fields; `field:re:regex` on one field

use regex::Regex;

/// A parsed query.
#[derive(Debug, Clone)]
pub enum Node {
    All,
    And(Vec<Node>),
    Or(Vec<Node>),
    Not(Box<Node>),
    Term(Term),
}

#[derive(Debug, Clone)]
pub enum Term {
    /// Matches anywhere in any field.
    Text(Regex),
    /// A whole field, by (case-insensitive, wildcard) field name.
    Field {
        name: Regex,
        value: Regex,
    },
    Deck(Regex),
    Tag(Regex),
    NoteType(Regex),
    CardOrdinal(u16),
    CardName(Regex),
    Is(Is),
    Flag(u8),
    Prop {
        prop: Prop,
        op: Cmp,
        value: f64,
    },
    Rated {
        days: u32,
        rating: Option<u8>,
    },
    Added(u32),
    Edited(u32),
    Introduced(u32),
    NoteIds(Vec<String>),
    CardIds(Vec<String>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Is {
    New,
    Learn,
    Review,
    Due,
    Suspended,
    Buried,
    Leech,
    Marked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prop {
    Interval,
    /// Days until due (negative = overdue).
    Due,
    Reps,
    Lapses,
    Stability,
    Difficulty,
    Retrievability,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cmp {
    Lt,
    Le,
    Eq,
    Ne,
    Ge,
    Gt,
}

impl Cmp {
    pub fn test(self, a: f64, b: f64) -> bool {
        match self {
            Cmp::Lt => a < b,
            Cmp::Le => a <= b,
            Cmp::Eq => (a - b).abs() < 1e-9,
            Cmp::Ne => (a - b).abs() >= 1e-9,
            Cmp::Ge => a >= b,
            Cmp::Gt => a > b,
        }
    }
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum SearchError {
    #[error("unbalanced parentheses")]
    Parens,
    #[error("unterminated quote")]
    Quote,
    #[error("{0}")]
    Invalid(String),
}

fn invalid(s: impl Into<String>) -> SearchError {
    SearchError::Invalid(s.into())
}

/// Turn an Anki glob into a regex body: `*` any run, `_` one char, `\*` and
/// `\_` literal.
fn glob_body(glob: &str) -> String {
    let mut out = String::new();
    let mut chars = glob.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some(n) => out.push_str(&regex::escape(&n.to_string())),
                None => out.push_str(r"\\"),
            },
            '*' => out.push_str(".*"),
            '_' => out.push('.'),
            c => out.push_str(&regex::escape(&c.to_string())),
        }
    }
    out
}

fn anchored(glob: &str) -> Regex {
    Regex::new(&format!("(?is)^{}$", glob_body(glob))).expect("escaped")
}

fn contains(glob: &str) -> Regex {
    Regex::new(&format!("(?is){}", glob_body(glob))).expect("escaped")
}

/// A name that also matches its children (`deck:a` matches `a::b`).
fn with_children(glob: &str) -> Regex {
    Regex::new(&format!("(?is)^{}(::.*)?$", glob_body(glob))).expect("escaped")
}

fn user_regex(re: &str) -> Result<Regex, SearchError> {
    Regex::new(&format!("(?i){re}")).map_err(|e| invalid(format!("bad regex: {e}")))
}

#[derive(Debug, PartialEq)]
enum Tok {
    Open,
    Close,
    Or,
    /// A term, and whether it was negated with a leading `-`.
    Word(String, bool),
}

fn tokenize(q: &str) -> Result<Vec<Tok>, SearchError> {
    let mut out = Vec::new();
    let chars: Vec<char> = q.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '(' {
            out.push(Tok::Open);
            i += 1;
            continue;
        }
        if c == ')' {
            out.push(Tok::Close);
            i += 1;
            continue;
        }
        let mut neg = false;
        if c == '-' && i + 1 < chars.len() && !chars[i + 1].is_whitespace() {
            neg = true;
            i += 1;
            if chars[i] == '(' {
                // -( … ): negate a group; mark with an empty negated word.
                out.push(Tok::Word(String::new(), true));
                continue;
            }
        }
        let mut word = String::new();
        let mut quoted = false;
        while i < chars.len() {
            let c = chars[i];
            if c == '\\' && i + 1 < chars.len() {
                // Keep escapes for the glob layer, except escaped quotes/parens.
                let n = chars[i + 1];
                if matches!(n, '"' | '(' | ')' | '-') {
                    word.push(n);
                } else {
                    word.push(c);
                    word.push(n);
                }
                i += 2;
                continue;
            }
            if c == '"' {
                quoted = !quoted;
                i += 1;
                continue;
            }
            if !quoted && (c.is_whitespace() || c == '(' || c == ')') {
                break;
            }
            word.push(c);
            i += 1;
        }
        if quoted {
            return Err(SearchError::Quote);
        }
        if !neg && (word == "or" || word == "OR") {
            out.push(Tok::Or);
        } else if !(word.is_empty() && !neg) {
            out.push(Tok::Word(word, neg));
        }
    }
    Ok(out)
}

/// Parse a query. An empty query matches everything.
pub fn parse(query: &str) -> Result<Node, SearchError> {
    let toks = tokenize(query)?;
    let mut pos = 0;
    let node = parse_or(&toks, &mut pos)?;
    if pos != toks.len() {
        return Err(SearchError::Parens);
    }
    Ok(node)
}

fn parse_or(toks: &[Tok], pos: &mut usize) -> Result<Node, SearchError> {
    let mut alts = vec![parse_and(toks, pos)?];
    while *pos < toks.len() && toks[*pos] == Tok::Or {
        *pos += 1;
        alts.push(parse_and(toks, pos)?);
    }
    Ok(if alts.len() == 1 {
        alts.pop().unwrap()
    } else {
        Node::Or(alts)
    })
}

fn parse_and(toks: &[Tok], pos: &mut usize) -> Result<Node, SearchError> {
    let mut items = Vec::new();
    while *pos < toks.len() {
        match &toks[*pos] {
            Tok::Close | Tok::Or => break,
            Tok::Open => {
                *pos += 1;
                let inner = parse_or(toks, pos)?;
                if toks.get(*pos) != Some(&Tok::Close) {
                    return Err(SearchError::Parens);
                }
                *pos += 1;
                items.push(inner);
            }
            Tok::Word(w, neg) if w.is_empty() && *neg => {
                *pos += 1;
                if toks.get(*pos) != Some(&Tok::Open) {
                    return Err(invalid("`-` must be followed by a term"));
                }
                *pos += 1;
                let inner = parse_or(toks, pos)?;
                if toks.get(*pos) != Some(&Tok::Close) {
                    return Err(SearchError::Parens);
                }
                *pos += 1;
                items.push(Node::Not(Box::new(inner)));
            }
            Tok::Word(w, neg) => {
                *pos += 1;
                let t = Node::Term(parse_term(w)?);
                items.push(if *neg { Node::Not(Box::new(t)) } else { t });
            }
        }
    }
    Ok(match items.len() {
        0 => Node::All,
        1 => items.pop().unwrap(),
        _ => Node::And(items),
    })
}

fn days(v: &str, what: &str) -> Result<u32, SearchError> {
    v.parse()
        .map_err(|_| invalid(format!("{what}: expects a number of days, got {v:?}")))
}

fn parse_term(w: &str) -> Result<Term, SearchError> {
    let Some((key, val)) = split_key(w) else {
        return Ok(Term::Text(contains(w)));
    };
    let lower = key.to_lowercase();
    Ok(match lower.as_str() {
        "deck" => Term::Deck(with_children(val)),
        "tag" => Term::Tag(with_children(val)),
        "note" => Term::NoteType(anchored(val)),
        "card" => match val.parse::<u16>() {
            Ok(n) if n >= 1 => Term::CardOrdinal(n - 1),
            _ => Term::CardName(anchored(val)),
        },
        "is" => Term::Is(match val.to_lowercase().as_str() {
            "new" => Is::New,
            "learn" => Is::Learn,
            "review" => Is::Review,
            "due" => Is::Due,
            "suspended" => Is::Suspended,
            "buried" => Is::Buried,
            "leech" => Is::Leech,
            "marked" => Is::Marked,
            other => return Err(invalid(format!("unknown is:{other}"))),
        }),
        "flag" => Term::Flag(
            val.parse()
                .ok()
                .filter(|f| *f <= 7)
                .ok_or_else(|| invalid("flag: expects 0 to 7"))?,
        ),
        "prop" => parse_prop(val)?,
        "rated" => {
            let mut parts = val.splitn(2, ':');
            let d = days(parts.next().unwrap_or(""), "rated")?;
            let rating = match parts.next() {
                Some(r) => Some(
                    r.parse::<u8>()
                        .ok()
                        .filter(|r| (1..=4).contains(r))
                        .ok_or_else(|| invalid("rated:N:R expects R from 1 to 4"))?,
                ),
                None => None,
            };
            Term::Rated { days: d, rating }
        }
        "added" => Term::Added(days(val, "added")?),
        "edited" => Term::Edited(days(val, "edited")?),
        "introduced" => Term::Introduced(days(val, "introduced")?),
        "nid" => Term::NoteIds(val.split(',').map(str::to_owned).collect()),
        "cid" => Term::CardIds(val.split(',').map(str::to_owned).collect()),
        "re" => Term::Text(user_regex(val)?),
        _ => {
            let value = match val.strip_prefix("re:") {
                Some(re) => user_regex(re)?,
                None => anchored(val),
            };
            Term::Field {
                name: anchored(key),
                value,
            }
        }
    })
}

/// `key:value` where key has no wildcard-escaped colon. Text containing a
/// colon but no key (`:foo`) stays text.
fn split_key(w: &str) -> Option<(&str, &str)> {
    let idx = w.find(':')?;
    if idx == 0 || w[..idx].contains('\\') {
        return None;
    }
    Some((&w[..idx], &w[idx + 1..]))
}

fn parse_prop(v: &str) -> Result<Term, SearchError> {
    let ops = [
        ("<=", Cmp::Le),
        (">=", Cmp::Ge),
        ("!=", Cmp::Ne),
        ("<", Cmp::Lt),
        (">", Cmp::Gt),
        ("=", Cmp::Eq),
    ];
    for (sym, op) in ops {
        if let Some(i) = v.find(sym) {
            let (name, value) = (&v[..i], &v[i + sym.len()..]);
            let prop = match name.to_lowercase().as_str() {
                "ivl" => Prop::Interval,
                "due" => Prop::Due,
                "reps" => Prop::Reps,
                "lapses" => Prop::Lapses,
                "s" | "stability" => Prop::Stability,
                "d" | "difficulty" => Prop::Difficulty,
                "r" | "retrievability" => Prop::Retrievability,
                other => return Err(invalid(format!("unknown prop:{other}"))),
            };
            let value = value
                .parse()
                .map_err(|_| invalid(format!("prop:{name} expects a number")))?;
            return Ok(Term::Prop { prop, op, value });
        }
    }
    Err(invalid("prop: expects a comparison, e.g. prop:ivl>=10"))
}

/// The facts about one card that a query can test, gathered by the store.
pub struct CardFacts<'a> {
    pub field_names: &'a [String],
    /// Field contents with HTML stripped.
    pub fields: &'a [String],
    pub tags: &'a [String],
    pub deck: &'a str,
    pub note_type: &'a str,
    pub template: &'a str,
    pub ordinal: u16,
    pub is: &'a dyn Fn(Is) -> bool,
    pub flag: u8,
    pub prop: &'a dyn Fn(Prop) -> Option<f64>,
    /// Days ago of each answer (0 = today) with its rating.
    pub answers: &'a [(u32, u8)],
    pub added_days_ago: u32,
    pub edited_days_ago: u32,
    pub note_id: &'a str,
    pub card_id: &'a str,
}

impl Node {
    pub fn matches(&self, f: &CardFacts) -> bool {
        match self {
            Node::All => true,
            Node::And(v) => v.iter().all(|n| n.matches(f)),
            Node::Or(v) => v.iter().any(|n| n.matches(f)),
            Node::Not(n) => !n.matches(f),
            Node::Term(t) => t.matches(f),
        }
    }
}

impl Term {
    fn matches(&self, f: &CardFacts) -> bool {
        match self {
            Term::Text(re) => f.fields.iter().any(|v| re.is_match(v)),
            Term::Field { name, value } => f
                .field_names
                .iter()
                .zip(f.fields)
                .any(|(n, v)| name.is_match(n) && value.is_match(v)),
            Term::Deck(re) => re.is_match(f.deck),
            Term::Tag(re) => f.tags.iter().any(|t| re.is_match(t)),
            Term::NoteType(re) => re.is_match(f.note_type),
            Term::CardOrdinal(n) => f.ordinal == *n,
            Term::CardName(re) => re.is_match(f.template),
            Term::Is(Is::Marked) => f.tags.iter().any(|t| t.eq_ignore_ascii_case("marked")),
            Term::Is(Is::Leech) => {
                f.tags.iter().any(|t| t.eq_ignore_ascii_case("leech")) || (f.is)(Is::Leech)
            }
            Term::Is(k) => (f.is)(*k),
            Term::Flag(n) => f.flag == *n,
            Term::Prop { prop, op, value } => (f.prop)(*prop).is_some_and(|v| op.test(v, *value)),
            Term::Rated { days, rating } => f
                .answers
                .iter()
                .any(|(ago, r)| ago < days && rating.is_none_or(|want| *r == want)),
            Term::Added(d) => f.added_days_ago < *d,
            Term::Edited(d) => f.edited_days_ago < *d,
            Term::Introduced(d) => f
                .answers
                .iter()
                .map(|(ago, _)| *ago)
                .max()
                .is_some_and(|first| first < *d),
            Term::NoteIds(ids) => ids.iter().any(|i| i == f.note_id),
            Term::CardIds(ids) => ids.iter().any(|i| i == f.card_id),
        }
    }
}

/// A short syntax guide for agents and the UI.
pub const SYNTAX_HELP: &str = "Anki search syntax. Words are ANDed; `a or b`; `-word` negates; \
(groups); \"quoted phrase\". `*` and `_` are wildcards. Text matches anywhere in fields; \
`field:value` matches a whole field (`front:*dog*`). deck:Name (with subdecks), tag:name \
(with child tags), note:Type, card:1 or card:Name, is:new|learn|review|due|suspended|buried|leech|marked, \
flag:0-7, prop:ivl>=10 | prop:due<=1 | prop:reps | prop:lapses | prop:s | prop:d | prop:r, \
rated:7 or rated:7:1 (answered Again in the last 7 days), added:N, edited:N, introduced:N, \
nid:ID,ID, cid:ID,ID, re:regex, field:re:regex.";

#[cfg(test)]
mod tests {
    use super::*;

    fn facts_match(q: &str) -> bool {
        let names = vec!["Front".to_string(), "Back".to_string()];
        let fields = vec!["The big dog".to_string(), "le chien".to_string()];
        let tags = vec!["animals::mammals".to_string(), "marked".to_string()];
        let is = |k: Is| matches!(k, Is::Review | Is::Due);
        let prop = |p: Prop| match p {
            Prop::Interval => Some(12.0),
            Prop::Retrievability => Some(0.85),
            _ => None,
        };
        let f = CardFacts {
            field_names: &names,
            fields: &fields,
            tags: &tags,
            deck: "Languages::French",
            note_type: "Basic (and reversed card)",
            template: "Card 2",
            ordinal: 1,
            is: &is,
            flag: 3,
            prop: &prop,
            answers: &[(0, 3), (5, 1)],
            added_days_ago: 10,
            edited_days_ago: 2,
            note_id: "n1",
            card_id: "c1",
        };
        parse(q).unwrap().matches(&f)
    }

    #[test]
    fn text_and_boolean() {
        assert!(facts_match(""));
        assert!(facts_match("dog"));
        assert!(facts_match("DOG chien"));
        assert!(!facts_match("dog cat"));
        assert!(facts_match("dog or cat"));
        assert!(facts_match("cat or (big -small)"));
        assert!(!facts_match("-dog"));
        assert!(facts_match("-(cat or mouse)"));
        assert!(facts_match("\"big dog\""));
        assert!(!facts_match("\"dog big\""));
        assert!(facts_match("b_g"));
        assert!(facts_match("d*g"));
        assert!(!facts_match("d\\*g"));
    }

    #[test]
    fn fields_and_places() {
        assert!(facts_match("front:*dog"));
        assert!(!facts_match("front:dog"));
        assert!(facts_match("back:\"le chien\""));
        assert!(facts_match("b*:le*"));
        assert!(facts_match("deck:languages"));
        assert!(facts_match("deck:Languages::French"));
        assert!(!facts_match("deck:French"));
        assert!(facts_match("deck:lang*"));
        assert!(facts_match("tag:animals"));
        assert!(!facts_match("tag:mammals"));
        assert!(facts_match("note:basic*"));
        assert!(facts_match("card:2"));
        assert!(facts_match("card:\"card 2\""));
        assert!(facts_match("front:re:^the"));
        assert!(facts_match("re:chi.n"));
    }

    #[test]
    fn state_props_and_dates() {
        assert!(facts_match("is:review is:due -is:new"));
        assert!(facts_match("is:marked"));
        assert!(facts_match("flag:3"));
        assert!(facts_match("prop:ivl>=10 prop:ivl<13"));
        assert!(!facts_match("prop:ivl>12"));
        assert!(facts_match("prop:r<0.9"));
        assert!(!facts_match("prop:s>1"), "unknown stability never matches");
        assert!(facts_match("rated:1"));
        assert!(!facts_match("rated:1:1"));
        assert!(facts_match("rated:6:1"));
        assert!(!facts_match("introduced:5"));
        assert!(facts_match("introduced:6"));
        assert!(facts_match("added:11 -added:10"));
        assert!(facts_match("edited:3"));
        assert!(facts_match("nid:x,n1 cid:c1"));
    }

    #[test]
    fn errors() {
        assert_eq!(parse("(dog").unwrap_err(), SearchError::Parens);
        assert_eq!(parse("dog)").unwrap_err(), SearchError::Parens);
        assert_eq!(parse("\"dog").unwrap_err(), SearchError::Quote);
        assert!(parse("is:nope").is_err());
        assert!(parse("prop:ivl").is_err());
        assert!(parse("flag:9").is_err());
        assert!(parse("re:(").is_err());
    }
}

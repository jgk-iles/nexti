//! Typed answers: marking what the learner typed against a card's
//! `{{type:…}}` answer.
//!
//! Anki compares character by character and paints every difference, so a
//! missing accent or a stray comma looks the same as a wrong word. Nexti marks
//! the answer the way a teacher would (and the way Duolingo and Memrise do):
//!
//! - case, punctuation (`¿¡.,;:!?'"…`) and extra spaces never count;
//! - a missing or wrong accent is accepted with a note, unless the user asks
//!   for strict accents (`AccentRule`), and `{{type:nc:…}}` ignores them;
//! - a small typo (one slip in a word of six letters or more, two in a long
//!   answer) is accepted with a note; short answers must be exact, so `pero`
//!   never passes for `perro`;
//! - alternatives are accepted: `a; b` or `a | b` (whole answers), `él/ella`
//!   (either word), and `(yo) hablo` (words in brackets are optional);
//! - the result says whether the answer was accepted and suggests a rating.
//!   The suggestion only preselects a button; intervals stay pure FSRS.
//!
//! `TypingMode::Exact` keeps Anki's behaviour for people who want it.

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use crate::model::Rating;

/// How strictly typed answers are marked.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TypingMode {
    /// Marked like a teacher would: see the module docs.
    #[default]
    Forgiving,
    /// Anki's comparison: every character must match.
    Exact,
}

/// How accents (combining marks, and letters such as ñ) count in
/// `TypingMode::Forgiving`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccentRule {
    /// A missing or wrong accent is accepted, with a note.
    #[default]
    Lenient,
    /// A missing or wrong accent makes the answer wrong (it is still pointed
    /// out as an accent slip).
    Strict,
    /// Accents are not checked at all (Anki's `{{type:nc:…}}`).
    Ignore,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TypingOptions {
    pub mode: TypingMode,
    pub accents: AccentRule,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Correct,
    /// Right apart from accents.
    Accent,
    /// Right apart from a small typo.
    Typo,
    Wrong,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TypedGrade {
    pub verdict: Verdict,
    /// Whether the answer counts as right.
    pub accepted: bool,
    /// Good when accepted, Again when not. A suggestion for the UI to
    /// preselect; the learner still chooses.
    pub suggested_rating: Rating,
    pub typed: String,
    /// The answer as the card gives it.
    pub expected: String,
    /// The accepted answer closest to what was typed.
    pub closest: String,
    /// Characters that differ only by accent.
    pub accent_slips: usize,
    /// Other characters added, missing, wrong or swapped.
    pub edits: usize,
    /// Self-contained HTML (with its own `<style>`) showing the result; it
    /// replaces the plain answer box on the card's back.
    pub feedback_html: String,
}

/// Mark `typed` against `expected` (plain text, as `{{type:…}}` gives it).
/// `None` when nothing was typed: the card then shows the answer as before.
pub fn grade(expected: &str, typed: &str, opts: TypingOptions) -> Option<TypedGrade> {
    let typed = tidy(typed);
    if typed.is_empty() {
        return None;
    }
    let expected = tidy(expected);
    let candidates = match opts.mode {
        TypingMode::Exact => vec![expected.clone()],
        TypingMode::Forgiving => accepted_answers(&expected),
    };
    let t: Vec<char> = typed.chars().collect();
    let (closest, steps) = candidates
        .iter()
        .map(|c| {
            let e: Vec<char> = c.chars().collect();
            (c, align(&t, &e, opts.mode))
        })
        .min_by_key(|(_, steps)| cost(steps))
        .expect("at least one candidate");
    let closest = closest.clone();
    let (edits, accent_slips) = counts(&steps);
    let verdict = match opts.mode {
        TypingMode::Exact if edits == 0 => Verdict::Correct,
        TypingMode::Exact => Verdict::Wrong,
        TypingMode::Forgiving => {
            let accents_count = accent_slips > 0 && opts.accents != AccentRule::Ignore;
            if edits == 0 && !accents_count {
                Verdict::Correct
            } else if edits == 0 {
                Verdict::Accent
            } else if edits <= typo_allowance(&closest) {
                Verdict::Typo
            } else {
                Verdict::Wrong
            }
        }
    };
    let accepted = match verdict {
        Verdict::Correct => true,
        Verdict::Wrong => false,
        Verdict::Accent | Verdict::Typo => {
            !(opts.accents == AccentRule::Strict && accent_slips > 0)
        }
    };
    let feedback_html = feedback(&steps, verdict, accepted, &closest, &expected, opts);
    Some(TypedGrade {
        verdict,
        accepted,
        suggested_rating: if accepted {
            Rating::Good
        } else {
            Rating::Again
        },
        typed,
        expected,
        closest,
        accent_slips,
        edits,
        feedback_html,
    })
}

/// Trimmed, NFC-normalised, with runs of whitespace as one space.
fn tidy(s: &str) -> String {
    s.nfc()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// How many slips (beyond accents) still count as a typo. Short answers must
/// be exact, so a one-letter change can't turn one word into another.
fn typo_allowance(answer: &str) -> usize {
    let letters = answer.chars().filter(|c| c.is_alphanumeric()).count();
    match letters {
        0..=5 => 0,
        6..=14 => 1,
        n => 2 + (n - 15) / 15,
    }
}

// ---- accepted answers --------------------------------------------------

const MAX_VARIANTS: usize = 32;

/// Every answer the card accepts: whole alternatives split on `;` or `|`,
/// optional `(words)`, and `a/b` word choices.
fn accepted_answers(expected: &str) -> Vec<String> {
    let mut out = Vec::new();
    for alt in expected.split([';', '|']) {
        for v in expand_optional(alt.trim()) {
            for v in expand_slashes(&v) {
                let v = tidy(&v);
                if !v.is_empty() && !out.contains(&v) && out.len() < MAX_VARIANTS {
                    out.push(v);
                }
            }
        }
    }
    if out.is_empty() {
        out.push(expected.to_owned());
    }
    out
}

/// `(yo) hablo` → `yo hablo`, `hablo`. Unbalanced brackets are left alone.
fn expand_optional(s: &str) -> Vec<String> {
    let Some(open) = s.find('(') else {
        return vec![s.to_owned()];
    };
    let Some(len) = s[open..].find(')') else {
        return vec![s.to_owned()];
    };
    let close = open + len;
    let (before, inner, after) = (&s[..open], &s[open + 1..close], &s[close + 1..]);
    let mut out = Vec::new();
    for rest in expand_optional(after) {
        out.push(format!("{before}{inner}{rest}"));
        out.push(format!("{before}{rest}"));
    }
    out.truncate(MAX_VARIANTS);
    out
}

/// `él/ella habla` → `él habla`, `ella habla`. Only slashes between letters
/// count, so `1/2` stays a fraction.
fn expand_slashes(s: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    for (i, word) in s.split(' ').enumerate() {
        let choices: Vec<&str> = if is_word_choice(word) {
            word.split('/').collect()
        } else {
            vec![word]
        };
        let mut next = Vec::new();
        for prefix in &out {
            for c in &choices {
                if next.len() < MAX_VARIANTS {
                    let sep = if i == 0 { "" } else { " " };
                    next.push(format!("{prefix}{sep}{c}"));
                }
            }
        }
        out = next;
    }
    out
}

fn is_word_choice(word: &str) -> bool {
    let parts: Vec<&str> = word.split('/').collect();
    parts.len() > 1
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(char::is_alphabetic))
}

// ---- alignment ---------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// Same character (or differing only by case, when forgiving).
    Same(char, char),
    /// Same letter, different accent.
    Accent(char, char),
    /// A different character.
    Wrong(char, char),
    /// Typed but not in the answer.
    Extra(char),
    /// In the answer but not typed.
    Missing(char),
    /// Two neighbouring letters swapped: typed ab, answer ba.
    Swap([char; 2], [char; 2]),
    /// Punctuation on either side, which doesn't count when forgiving.
    SkipTyped(char),
    SkipAnswer(char),
}

/// Lower is better; edits weigh far more than accent slips.
fn cost(steps: &[Step]) -> usize {
    let (edits, accents) = counts(steps);
    edits * 1000 + accents
}

fn counts(steps: &[Step]) -> (usize, usize) {
    let mut edits = 0;
    let mut accents = 0;
    for s in steps {
        match s {
            Step::Accent(..) => accents += 1,
            Step::Wrong(..) | Step::Extra(_) | Step::Missing(_) | Step::Swap(..) => edits += 1,
            _ => {}
        }
    }
    (edits, accents)
}

/// The base letter, lowercased, without accents (`É` → `e`, `ñ` → `n`).
fn base(c: char) -> String {
    c.to_lowercase()
        .flat_map(|l| l.nfd())
        .filter(|ch| !is_combining_mark(*ch))
        .collect()
}

fn ignorable(c: char) -> bool {
    !c.is_alphanumeric() && !c.is_whitespace()
}

const MAX_ALIGN: usize = 600;

/// The cheapest way to turn `t` (typed) into `e` (expected): a weighted
/// Damerau-Levenshtein alignment with a backtrace.
fn align(t: &[char], e: &[char], mode: TypingMode) -> Vec<Step> {
    if t.len() > MAX_ALIGN || e.len() > MAX_ALIGN {
        // Too long to align: all or nothing.
        let same = t == e;
        return if same {
            t.iter().map(|c| Step::Same(*c, *c)).collect()
        } else {
            let mut v: Vec<Step> = t.iter().map(|c| Step::Extra(*c)).collect();
            v.extend(e.iter().map(|c| Step::Missing(*c)));
            v
        };
    }
    let forgiving = mode == TypingMode::Forgiving;
    const EDIT: usize = 1000;
    let tb: Vec<String> = t.iter().map(|c| base(*c)).collect();
    let eb: Vec<String> = e.iter().map(|c| base(*c)).collect();
    let pair = |i: usize, j: usize| -> (usize, Step) {
        let (a, b) = (t[i], e[j]);
        if a == b {
            (0, Step::Same(a, b))
        } else if !forgiving {
            (EDIT, Step::Wrong(a, b))
        } else if a.to_lowercase().eq(b.to_lowercase()) {
            (0, Step::Same(a, b))
        } else if tb[i] == eb[j] && !tb[i].is_empty() {
            (1, Step::Accent(a, b))
        } else {
            (EDIT, Step::Wrong(a, b))
        }
    };
    let extra = |c: char| {
        if forgiving && ignorable(c) {
            (0, Step::SkipTyped(c))
        } else {
            (EDIT, Step::Extra(c))
        }
    };
    let missing = |c: char| {
        if forgiving && ignorable(c) {
            (0, Step::SkipAnswer(c))
        } else {
            (EDIT, Step::Missing(c))
        }
    };
    let (n, m) = (t.len(), e.len());
    let w = m + 1;
    let mut d = vec![0usize; (n + 1) * w];
    // 0 diag, 1 up (extra typed), 2 left (missing), 3 swap
    let mut from = vec![0u8; (n + 1) * w];
    for i in 1..=n {
        d[i * w] = d[(i - 1) * w] + extra(t[i - 1]).0;
        from[i * w] = 1;
    }
    for j in 1..=m {
        d[j] = d[j - 1] + missing(e[j - 1]).0;
        from[j] = 2;
    }
    for i in 1..=n {
        for j in 1..=m {
            let mut best = (d[(i - 1) * w + j - 1] + pair(i - 1, j - 1).0, 0u8);
            let up = d[(i - 1) * w + j] + extra(t[i - 1]).0;
            if up < best.0 {
                best = (up, 1);
            }
            let left = d[i * w + j - 1] + missing(e[j - 1]).0;
            if left < best.0 {
                best = (left, 2);
            }
            if forgiving
                && i > 1
                && j > 1
                && tb[i - 1] == eb[j - 2]
                && tb[i - 2] == eb[j - 1]
                && tb[i - 1] != tb[i - 2]
            {
                let swap = d[(i - 2) * w + j - 2] + EDIT;
                if swap < best.0 {
                    best = (swap, 3);
                }
            }
            d[i * w + j] = best.0;
            from[i * w + j] = best.1;
        }
    }
    let mut steps = Vec::new();
    let (mut i, mut j) = (n, m);
    while i > 0 || j > 0 {
        match from[i * w + j] {
            0 => {
                steps.push(pair(i - 1, j - 1).1);
                i -= 1;
                j -= 1;
            }
            1 => {
                steps.push(extra(t[i - 1]).1);
                i -= 1;
            }
            2 => {
                steps.push(missing(e[j - 1]).1);
                j -= 1;
            }
            _ => {
                steps.push(Step::Swap([t[i - 2], t[i - 1]], [e[j - 2], e[j - 1]]));
                i -= 2;
                j -= 2;
            }
        }
    }
    steps.reverse();
    steps
}

// ---- feedback HTML -----------------------------------------------------

const STYLE: &str = "<style>\
.nx-typed{margin:.4em auto;max-width:34em;text-align:center;line-height:1.5}\
.nx-verdict{display:inline-block;font:600 13px/1 Inter,system-ui,sans-serif;letter-spacing:.01em;padding:7px 12px;border-radius:999px;margin-bottom:.6em}\
.nx-ok .nx-verdict{color:var(--nx-good,#1f8a5b);background:rgba(47,158,106,.14)}\
.nx-near .nx-verdict{color:var(--nx-hard,#a86f0c);background:rgba(214,152,36,.16)}\
.nx-wrong .nx-verdict{color:var(--nx-again,#c2453a);background:rgba(208,86,75,.14)}\
.nightMode .nx-ok .nx-verdict{color:var(--nx-good,#6fd3a2)}.nightMode .nx-near .nx-verdict{color:var(--nx-hard,#f0c066)}.nightMode .nx-wrong .nx-verdict{color:var(--nx-again,#f08a80)}\
.nx-row{margin:.15em 0}\
.nx-label{display:block;font:500 11px/1.4 Inter,system-ui,sans-serif;text-transform:uppercase;letter-spacing:.08em;opacity:.55}\
.nx-yours{opacity:.8}\
.nx-yours.nx-struck{text-decoration:line-through;text-decoration-thickness:1px;opacity:.55}\
.nx-typed mark{color:inherit;background:none;border-radius:3px;padding:0 1px}\
.nx-typed mark.nx-acc{background:rgba(214,152,36,.22);box-shadow:inset 0 -2px #d69824}\
.nx-typed mark.nx-err{background:rgba(208,86,75,.18);box-shadow:inset 0 -2px #d0564b}\
.nx-typed mark.nx-gap{display:inline-block;width:2px;height:.9em;padding:0;margin:0 1px;vertical-align:-.05em;background:#d0564b}\
.nx-typed mark.nx-miss{background:rgba(214,152,36,.22)}\
.nx-alts{font-size:.7em;opacity:.6;margin-top:.4em}\
</style>";

fn feedback(
    steps: &[Step],
    verdict: Verdict,
    accepted: bool,
    closest: &str,
    expected: &str,
    opts: TypingOptions,
) -> String {
    let (class, label) = match (verdict, accepted) {
        (Verdict::Correct, _) => ("nx-ok", "Correct"),
        (Verdict::Accent, true) => ("nx-near", "Correct · mind the accents"),
        (Verdict::Accent, false) => ("nx-wrong", "Check the accents"),
        (Verdict::Typo, true) => ("nx-near", "Correct · small typo"),
        (Verdict::Typo, false) => ("nx-wrong", "Almost · check the accents"),
        (Verdict::Wrong, _) => ("nx-wrong", "Not quite"),
    };
    let mut html = format!(
        r#"{STYLE}<div id="typeans" class="nx-typed {class}"><div class="nx-verdict">{label}</div>"#
    );
    let char_marks = verdict != Verdict::Wrong || opts.mode == TypingMode::Exact;
    match verdict {
        Verdict::Correct => {
            html.push_str(&format!(
                r#"<div class="nx-row nx-answer">{}</div>"#,
                esc(closest)
            ));
        }
        _ if char_marks => {
            let (yours, answer) = char_lines(steps);
            html.push_str(&format!(
                r#"<div class="nx-row"><span class="nx-label">You typed</span><span class="nx-yours">{yours}</span></div><div class="nx-row"><span class="nx-label">Answer</span><span class="nx-answer">{answer}</span></div>"#
            ));
        }
        _ => {
            let typed: String = steps
                .iter()
                .filter_map(|s| match s {
                    Step::Same(a, _)
                    | Step::Accent(a, _)
                    | Step::Wrong(a, _)
                    | Step::Extra(a)
                    | Step::SkipTyped(a) => Some(a.to_string()),
                    Step::Swap(a, _) => Some(a.iter().collect()),
                    Step::Missing(_) | Step::SkipAnswer(_) => None,
                })
                .collect();
            html.push_str(&format!(
                r#"<div class="nx-row"><span class="nx-label">You typed</span><span class="nx-yours nx-struck">{}</span></div><div class="nx-row"><span class="nx-label">Answer</span><span class="nx-answer">{}</span></div>"#,
                esc(&typed),
                missed_words(&typed, closest)
            ));
        }
    }
    if verdict != Verdict::Correct && opts.mode == TypingMode::Forgiving && closest != expected {
        html.push_str(&format!(
            r#"<div class="nx-alts">Accepted: {}</div>"#,
            esc(expected)
        ));
    }
    html.push_str("</div>");
    html
}

/// Both lines with the differing characters marked.
fn char_lines(steps: &[Step]) -> (String, String) {
    let mut yours = String::new();
    let mut answer = String::new();
    let mark = |out: &mut String, class: &str, s: &str| {
        out.push_str(&format!(r#"<mark class="{class}">{}</mark>"#, esc(s)));
    };
    for s in steps {
        match *s {
            Step::Same(a, b) => {
                yours.push_str(&esc(&a.to_string()));
                answer.push_str(&esc(&b.to_string()));
            }
            Step::SkipTyped(a) => yours.push_str(&esc(&a.to_string())),
            Step::SkipAnswer(b) => answer.push_str(&esc(&b.to_string())),
            Step::Accent(a, b) => {
                mark(&mut yours, "nx-acc", &a.to_string());
                mark(&mut answer, "nx-acc", &b.to_string());
            }
            Step::Wrong(a, b) => {
                mark(&mut yours, "nx-err", &a.to_string());
                mark(&mut answer, "nx-err", &b.to_string());
            }
            Step::Extra(a) => mark(&mut yours, "nx-err", &a.to_string()),
            Step::Missing(b) => {
                if !yours.ends_with(r#"<mark class="nx-gap"></mark>"#) {
                    yours.push_str(r#"<mark class="nx-gap"></mark>"#);
                }
                mark(&mut answer, "nx-err", &b.to_string());
            }
            Step::Swap(a, b) => {
                mark(&mut yours, "nx-err", &a.iter().collect::<String>());
                mark(&mut answer, "nx-err", &b.iter().collect::<String>());
            }
        }
    }
    (yours, answer)
}

/// The answer with the words the learner didn't get highlighted.
fn missed_words(typed: &str, answer: &str) -> String {
    let key = |w: &str| -> String {
        w.chars()
            .filter(|c| !ignorable(*c))
            .map(base)
            .collect::<String>()
    };
    let got: Vec<String> = typed.split(' ').map(key).collect();
    // Runs of missed words share one highlight.
    let mut out = String::new();
    let mut open = false;
    for (i, w) in answer.split(' ').enumerate() {
        let k = key(w);
        let missed = !k.is_empty() && !got.contains(&k);
        if open && !missed {
            out.push_str("</mark>");
            open = false;
        }
        if i > 0 {
            out.push(' ');
        }
        if missed && !open {
            out.push_str(r#"<mark class="nx-miss">"#);
            open = true;
        }
        out.push_str(&esc(w));
    }
    if open {
        out.push_str("</mark>");
    }
    out
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g(expected: &str, typed: &str) -> TypedGrade {
        grade(expected, typed, TypingOptions::default()).unwrap()
    }

    fn with(expected: &str, typed: &str, mode: TypingMode, accents: AccentRule) -> TypedGrade {
        grade(expected, typed, TypingOptions { mode, accents }).unwrap()
    }

    #[test]
    fn nothing_typed_is_no_grade() {
        assert!(grade("hola", "   ", TypingOptions::default()).is_none());
    }

    #[test]
    fn case_punctuation_and_spaces_dont_count() {
        for typed in ["que tal", "Qué tal", "  ¿qué   tal? ", "QUÉ TAL!"] {
            let r = g("¿Qué tal?", typed);
            assert!(r.accepted, "{typed}");
        }
        let r = g("¿Qué tal?", "qué tal");
        assert_eq!(r.verdict, Verdict::Correct);
        assert_eq!(r.suggested_rating, Rating::Good);
    }

    #[test]
    fn missing_accent_is_accepted_with_a_note() {
        let r = g("canción", "cancion");
        assert_eq!(r.verdict, Verdict::Accent);
        assert!(r.accepted);
        assert_eq!(r.accent_slips, 1);
        assert!(r.feedback_html.contains(r#"<mark class="nx-acc">o</mark>"#));
        assert!(r.feedback_html.contains(r#"<mark class="nx-acc">ó</mark>"#));
        // ñ counts as an accent slip too.
        assert_eq!(g("año", "ano").verdict, Verdict::Accent);
    }

    #[test]
    fn decomposed_input_matches_composed_answer() {
        assert_eq!(g("canción", "cancio\u{301}n").verdict, Verdict::Correct);
    }

    #[test]
    fn strict_accents_mark_it_wrong() {
        let r = with(
            "canción",
            "cancion",
            TypingMode::Forgiving,
            AccentRule::Strict,
        );
        assert_eq!(r.verdict, Verdict::Accent);
        assert!(!r.accepted);
        assert_eq!(r.suggested_rating, Rating::Again);
    }

    #[test]
    fn ignored_accents_are_simply_correct() {
        let r = with(
            "canción",
            "cancion",
            TypingMode::Forgiving,
            AccentRule::Ignore,
        );
        assert_eq!(r.verdict, Verdict::Correct);
    }

    #[test]
    fn small_typos_pass_in_longer_answers_only() {
        let r = g("biblioteca", "bibloteca");
        assert_eq!(r.verdict, Verdict::Typo);
        assert!(r.accepted);
        // A swap is one slip.
        assert_eq!(g("necesito", "neceisto").verdict, Verdict::Typo);
        // Short words must be exact: pero is not perro.
        assert_eq!(g("perro", "pero").verdict, Verdict::Wrong);
        // Two slips in a medium answer is wrong.
        assert_eq!(g("biblioteca", "bilbotec").verdict, Verdict::Wrong);
    }

    #[test]
    fn wrong_answers_highlight_missed_words() {
        let r = g("Me gustaría un café", "me gusta el te");
        assert_eq!(r.verdict, Verdict::Wrong);
        assert!(!r.accepted);
        assert_eq!(r.suggested_rating, Rating::Again);
        assert!(r.feedback_html.contains("nx-struck"));
        assert!(
            r.feedback_html
                .contains(r#"Me <mark class="nx-miss">gustaría un café</mark>"#)
        );
        assert!(
            !r.feedback_html
                .contains(r#"<mark class="nx-miss">Me</mark>"#)
        );
    }

    #[test]
    fn alternatives_and_optional_words() {
        assert_eq!(g("hello; hi", "hi").verdict, Verdict::Correct);
        assert_eq!(g("hello | hi", "Hello").verdict, Verdict::Correct);
        assert_eq!(g("(yo) hablo", "hablo").verdict, Verdict::Correct);
        assert_eq!(g("(yo) hablo", "yo hablo").verdict, Verdict::Correct);
        assert_eq!(g("él/ella habla", "ella habla").verdict, Verdict::Correct);
        assert_eq!(g("él/ella habla", "el habla").verdict, Verdict::Accent);
        // Fractions are not word choices.
        assert_eq!(g("1/2", "1").verdict, Verdict::Wrong);
        let r = g("hello; hi", "helo");
        assert_eq!(r.closest, "hello");
    }

    #[test]
    fn exact_mode_is_ankis_comparison() {
        let r = with("Canción", "canción", TypingMode::Exact, AccentRule::Lenient);
        assert_eq!(r.verdict, Verdict::Wrong);
        assert!(r.feedback_html.contains(r#"<mark class="nx-err">c</mark>"#));
        assert!(r.feedback_html.contains(r#"<mark class="nx-err">C</mark>"#));
        let r = with("Canción", "Canción", TypingMode::Exact, AccentRule::Lenient);
        assert_eq!(r.verdict, Verdict::Correct);
    }

    #[test]
    fn feedback_escapes_html() {
        let r = g("a < b", "a <b>");
        assert!(!r.feedback_html.contains("<b>"));
    }
}

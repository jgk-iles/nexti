//! Spike: replace Anki MathJax delimiters \( \) and \[ \] with MathML Core, timing it.
use math_core::{LatexToMathML, MathCoreConfig, MathDisplay};
use std::time::Instant;
fn main() {
    let src = std::fs::read_to_string(std::env::args().nth(1).unwrap()).unwrap();
    let conv = LatexToMathML::new(MathCoreConfig::default(), vec![]).unwrap();
    let t = Instant::now();
    let mut out = String::new();
    let mut rest = src.as_str();
    let mut n = 0;
    while let Some(i) = rest.find('\\') {
        let (open, close, disp) = match &rest[i..i + 2] {
            "\\(" => ("\\(", "\\)", MathDisplay::Inline),
            "\\[" => ("\\[", "\\]", MathDisplay::Block),
            _ => { out.push_str(&rest[..i + 1]); rest = &rest[i + 1..]; continue; }
        };
        out.push_str(&rest[..i]);
        let body_start = i + open.len();
        let end = rest[body_start..].find(close).unwrap() + body_start;
        let r = conv.convert_with_local_state(&rest[body_start..end], disp).unwrap();
        out.push_str(&r.mathml);
        n += 1;
        rest = &rest[end + close.len()..];
    }
    out.push_str(rest);
    eprintln!("converted {n} expressions in {:?}", t.elapsed());
    print!("{out}");
}

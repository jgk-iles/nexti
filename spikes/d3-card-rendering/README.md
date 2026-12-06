# D3 spike tooling (card rendering)

Throwaway tools behind `docs/spikes/d3-card-rendering.md`. Not part of the workspace; each Rust probe is its own standalone crate.

| File | What it does |
| --- | --- |
| `survey.py <dir>` | Scans note-type templates/CSS for scripts, storage, network use and CSS features |
| `make_cards.py` | Builds reviewer-like card pages from real templates (crude template filling) into `/tmp/spike/cards` |
| `tex2mml/` | Converts Anki `\(..\)` / `\[..\]` math to MathML Core with `math-core`, timing it |
| `chromium.js` | Screenshots and timings in Chromium via Playwright (stand-in for a system webview) |
| `blitz-probe/` | Renders a card page with Blitz (Stylo + Taffy + Parley + Vello CPU, no JS) to PNG, timing it |
| `montage.py` | Side-by-side Chromium vs Blitz images |

The GPUI + webview prototype lives in `crates/nexti-desktop/examples/card_webview.rs`.

Corpus used (cloned at run time, not committed): `anki-geo/ultimate-geography`, `AnKingMed/AnKing-Note-Types`, plus Anki's stock Basic/Cloze CSS. Scripts expect the clones under `/tmp/corpus` and MathJax 3 (`npm pack mathjax@3`) under `/tmp/spike/vendor`.

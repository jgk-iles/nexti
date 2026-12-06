# Spike D3: rendering Anki card HTML in the GPUI desktop app

Issue: #3 (M0.4). Date: 6 December 2026. Status: **recommendation awaiting Joe's approval.**

## Recommendation (TL;DR)

**Use one embedded system webview (via `wry`) for the card area only, and draw everything else natively in GPUI.** Cards are rendered to HTML in `nexti-core` (shared with the web client, REST and MCP), and swapped into a long-lived webview in place, so a new card shows in about one frame.

- It is not Electron: no bundled browser, no JS app. The OS's own engine (WKWebView on macOS, WebView2 on Windows, WebKitGTK on Linux) draws one rectangle. Deck list, buttons, editor chrome, shortcuts and ACP pane stay native GPUI.
- It is the only option that renders real shared decks correctly today. All 14 AnKing note types depend on JavaScript; native rendering breaks them and gets plain CSS wrong too (measured below).
- Deck JavaScript runs, but sandboxed: strict CSP (no network, media only from the collection over a private `nexti://` scheme), no bridge to the app except a tiny message API.
- Main risk: **Linux on Wayland**. wry can only embed a child webview into X11 windows, and GPUI draws its own Wayland surfaces. Plan: X11/XWayland first on Linux, then an offscreen engine (WPE WebKit or Servo) drawn into GPUI as a texture. macOS and Windows are fine.

Not recommended: converting HTML into GPUI elements (a browser engine's worth of work and still no JS), or a native/webview hybrid (two renderers, visible inconsistencies, no speed gain since the webview swap is already a frame). Blitz and Servo are worth re-checking in 2027 (see "Watch list").

## The problem

Anki note types are HTML templates plus user CSS, and often user JavaScript. Fields hold HTML (formatting, tables, images, `[sound:]` tags, MathJax `\(..\)`). GPUI has no HTML engine. Whatever we pick must show Joe's collection and popular shared decks faithfully, be fast, work on macOS, Windows and Linux, and not let a downloaded deck's scripts do harm.

## Options considered

| | A. System webview for the card (wry) | B. HTML to native GPUI elements | C. Hybrid: native for simple cards, webview for the rest | D. Embedded Rust engine (Blitz or Servo) drawn into GPUI |
| --- | --- | --- | --- | --- |
| Fidelity with real decks | Full (same engines as Anki/AnkiDroid/AnkiMobile) | Low: subset of HTML/CSS, no JS | Mixed, and inconsistent between cards | Blitz: medium CSS, no JS. Servo: high, with JS |
| JS in shared decks | Yes, sandboxed | No | Only on the webview path | Blitz no; Servo yes |
| MathJax | Bundled MathJax 3, loaded once | Needs LaTeX→MathML plus a native math layout engine | Both | MathML needed (Blitz has no MathML yet) |
| Speed | Card swap ≈ 1 frame; webview start ≈ 0.1–0.4 s once per session, can prewarm | Fastest possible | Fast, but two paths to keep in sync | Blitz ≈ 10–15 ms per card (CPU paint) |
| App size / memory | ~0 MB added (OS engine); one extra web process (tens of MB, not measured here) | none | as A | Blitz probe binary 31 MB (release, unstripped); Servo larger, not measured |
| Cross-platform | macOS, Windows: good. Linux: X11 good, **Wayland needs work** | All | as A | All (renders to a texture) |
| Overlays over the card | Native child view sits above GPUI: menus/popovers can't overlap the card (workarounds below) | No issue | as A | No issue |
| Effort | Small: a working prototype is in this PR | Very large, never "done" | Largest | Blitz: medium + missing features; Servo: large integration, young API |

## What we measured

All numbers come from a cloud Linux box (x86_64, no GPU). Treat them as relative, not absolute. Tooling is in `spikes/d3-card-rendering/` and can be re-run.

### 1. How much do real note types rely on JS?

Scanned the public templates of two very popular shared decks (`survey.py`):

- **AnKing (14 note types, the most used medical decks): 14 of 14 use JavaScript**, 170–1,100 lines per back template. Features: hint buttons, "cloze one by one", keyboard shortcuts, clickable tag links, `sessionStorage` persistence between front and back, auto-flip, and one `fetch` to Wikipedia. Without JS these cards lose most of their behaviour.
- **Ultimate Geography: plain HTML/CSS** (images, SVG, night mode). Only an experimental map template loads external scripts.
- **Anki's own stock types**: Basic and Cloze are plain HTML/CSS; Anki's built-in Image Occlusion is rendered by JavaScript.

So "no JS" means breaking a large share of shared decks and Anki's own Image Occlusion.

### 2. Fidelity: Chromium vs Blitz on 8 sample cards

Cards built from real templates (`make_cards.py`): stock Basic, a cloze with list and table, MathJax, MathML, Ultimate Geography flag card, AnKingOverhaul back side, Japanese furigana and vertical text, and a card with user CSS (grid, float, variables, pill tags). Rendered with Chromium (stand-in for a system webview) and with Blitz 0.3.0-beta.6, the most complete Rust-native HTML/CSS engine without JS.

![Chromium (left) vs Blitz (right)](d3/chromium-vs-blitz.png)

Blitz got right: basic text, cloze styling, lists, images/SVG, colours, shadows, rounded corners, CSS grid and variables, inline-flex. Blitz got wrong:

- **MathML**: not supported, math renders as a flat string. Any native path needs its own math layout.
- **Ruby (furigana)**: not supported; readings render inline. This matters for Japanese decks, a big Anki audience.
- **Vertical text** (`writing-mode`): not supported.
- **Floats**: the floated image box overlapped other content.
- **Table borders** from the `border` attribute: missing.
- **Font fallback**: `arial` fell back to a serif font.
- **JS**: none, so the AnKing card shows static markup only.

A from-scratch GPUI converter (option B) would start far behind Blitz, which already uses Firefox's style engine (Stylo).

### 3. Speed

| Step | Result |
| --- | --- |
| Chromium cold load of a card page | 20–65 ms (MathJax page: 350 ms, mostly loading the 2 MB script) |
| **Chromium in-place card swap** (`innerHTML` + layout + next frame, including MathJax typesetting) | **15–17 ms, i.e. one 60 Hz frame**, for every card including AnKing and MathJax |
| Blitz parse + style + layout | 9–13 ms warm |
| Blitz CPU paint at 2× (1200 px wide) | 2–4 ms |
| LaTeX → MathML with `math-core` (Rust) | 3 expressions in 0.05 ms |

The webview path is not slower for the user, as long as we never navigate per card: load the shell once, then swap content. The one-off cost is creating the webview (a few hundred ms), which we hide by creating it at launch in the background or when the deck list opens.

### 4. GPUI + webview prototype

`crates/nexti-desktop/examples/card_webview.rs` puts a wry webview inside a GPUI window at the pinned Zed revision:

- GPUI lays out the card area; a `canvas` prepaint moves the native webview over it every frame, so it resizes with the window.
- The shell page is served from `nexti://` with a CSP of `default-src 'none'`; deck CSS and inline scripts are allowed, network is not. The demo deck includes a card whose script runs, and a card whose `fetch` is blocked.
- Cards are swapped with `evaluate_script("nexti.show(css, html, ord, night)")`, which re-runs inline scripts the way Anki's reviewer does.
- Keys pressed inside the webview are forwarded to Rust over IPC, so Space and the rating keys work wherever focus is.
- The page reports when a swap is on screen; the status bar shows the real swap time for each platform's engine.

GPUI's `Window` implements `HasWindowHandle`, which is what wry's `build_as_child` needs. **It runs**: on this Linux box (X11 via Xvfb, software rendering, debug build) the native GPUI chrome and the WebKitGTK card area work together, deck JS runs, the CSP blocks the card's `fetch`, and Space advances cards from either side.

![GPUI window with a webview card area: MathML card, deck JS running, network blocked](d3/gpui-webview-prototype.png)

Swap time there was 45–70 ms (180 ms for the first two), but that box has no GPU and the prototype only polls the webview every 8 ms, so this is a worst case; Chromium on the same box swapped in one frame. Joe can run it on macOS with `cargo run -p nexti-desktop --example card_webview` to see WKWebView numbers. MathML in WebKitGTK also looked rough without a math font, which is why the plan bundles MathJax.

Two things the prototype found:

- **The existing scaffold ran headless on Linux.** The Zed workspace turns off GPUI's Linux display backends by default, so `nexti-desktop` never opened a window on Linux. This PR enables `x11` and `wayland` on `gpui_platform`.
- **GPUI's X11 backend gives an XCB window handle; wry only accepts Xlib.** Both name the same X window, so the example converts it (about 15 lines).

## How it would work (if approved)

1. **`nexti-core` renders cards to HTML.** Template filling (fields, conditionals, `cloze:`, `type:`, `hint:`, `FrontSide`, `tts`), media reference rewriting to `nexti://media/...`, and `[sound:]` extraction. Same output feeds the desktop webview, the phase-2 web client (which is a browser anyway), REST/MCP (agents get HTML and a plain-text version), and later mobile webviews. One renderer, every surface, as AGENTS.md asks.
2. **Desktop: one reviewer webview per window**, created early and reused for study, the note editor's live preview and the template editor's preview.
3. **Audio is native**, not in the webview: `[sound:]` and TTS play through a Rust audio player, so replay shortcuts and auto-play work without JS. HTML5 `<audio>` inside cards still works.
4. **MathJax 3 is bundled** and served from `nexti://`, loaded once in the shell, so math looks exactly like Anki. Rust `math-core` provides MathML for agents and plain-text exports.
5. **Security model for deck JS**
   - CSP blocks all network by default; images, fonts, audio only from the collection.
   - No general bridge into the app. The page can only post a few messages (shown, key, "show answer", "play audio"), validated in Rust. An Anki-style `pycmd` shim covers common deck scripts.
   - The webview never gets file or cookie access, and devtools are off in release builds.
   - Per-note-type setting "Allow network for this note type" for the rare deck that needs it (for example AnKing's Wikipedia lookup), off by default.
6. **Overlays**: native child webviews draw above GPUI, so a menu or palette can't cover the card. Design the study screen so overlays sit outside the card area; where one must cover it (command palette, modals), snapshot the webview to an image and hide the live view while the overlay is open.
7. **Night mode**: pass `nightMode`/`night_mode` classes (Anki's convention), so existing deck CSS keeps working.

## Platform notes and risks

| Platform | Engine | Status |
| --- | --- | --- |
| macOS 11+ | WKWebView (Safari engine), always present | Good |
| Windows 10/11 | WebView2 (Edge/Chromium), preinstalled on Windows 11 and current Windows 10 | Good. Installer should bootstrap the runtime if missing |
| Linux, X11 or XWayland | WebKitGTK 4.1 (system package) | Works. Needs GTK initialised and pumped alongside GPUI (done in the prototype) |
| Linux, native Wayland | — | **wry can't embed a child into a non-GTK Wayland surface.** Short term: run GPUI under XWayland when a webview is needed. Long term: render the card offscreen (WPE WebKit, or Servo) into a GPUI texture |

Other risks: WebKitGTK versions vary by distro (we should test Ubuntu LTS, Fedora, Arch); webview text rendering won't match GPUI's exactly (acceptable: the card is "content", the chrome is native); and the M1.5 import report should flag note types with scripts or external resources, starting with Joe's own collection.

## Watch list

- **Blitz** (Dioxus): impressive for CSS, renders in ~15 ms, pure Rust. Missing MathML, ruby, vertical text, robust floats and JS. Could later serve card thumbnails or a no-webview fallback. Re-check in 2027.
- **Servo** (on crates.io since April 2026, 0.8 now): full engine with JS and offscreen rendering, so it could fix the Wayland gap and give identical rendering everywhere. Young embedding API and a large dependency. The most credible long-term alternative to system webviews.
- **WPE WebKit**: WebKit built for embedding with offscreen buffers; the likely Linux Wayland answer if Servo isn't ready.

## Decision requested

Approve **option A**: system webview (wry) for the card area only, native GPUI for everything else, card HTML rendered in `nexti-core`, deck JS on but sandboxed with network off by default. If approved, D3 is closed and M2.3 (study screen) builds on the prototype.

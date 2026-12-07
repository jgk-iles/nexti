# Anki note types and template features: what Nexti supports

Nexti renders cards in `nexti-core` (`crates/nexti-core/src/render.rs` and `render/`), so every surface (desktop, REST, MCP) shows the same HTML. This page tracks how that renderer, the `.apkg` importer and the Tauri study screen cover what Anki can do. Checked against Anki's source (`rslib/src/cloze.rs`, `template_filters.rs`, `latex.rs`, `image_occlusion/`, `ts/routes/image-occlusion/`) in December 2026.

Legend: ✅ supported · 🟡 partly · ❌ not yet · ➖ not planned

## Note types

Anki's stock types are all ordinary templates, so any deck that uses them, or a customised copy, imports and studies as written.

| Anki note type | Status | Notes |
| --- | --- | --- |
| Basic | ✅ | |
| Basic (and reversed card) | ✅ | Two templates, two cards per note. |
| Basic (optional reversed card) | ✅ | Second card only when "Add Reverse" is filled (`{{#Add Reverse}}`). |
| Basic (type in the answer) | 🟡 | Renders the input box and the expected answer. Comparing what you typed is being redesigned in a separate piece of work. |
| Cloze | ✅ | Nested clozes, hints, `{{c1,2::…}}` (one deletion on several cards), cards only from fields the template uses with `cloze:`. |
| Image Occlusion (Anki 23.10+) | ✅ | Rectangles, ellipses, polygons and text labels; "hide all, guess one" and "hide one, guess one"; Toggle Masks button. Masks are drawn as SVG by the core, so they appear in the first frame. New notes: pick Image Occlusion on the Add screen and draw masks on the image (agents can use the `image_occlusion_field` MCP tool). |
| Image Occlusion Enhanced (old add-on) | ✅ | Its masks are ordinary SVG images in fields, so they show as images. |
| Custom note types | ✅ | Any fields, templates and CSS. Deck CSS is kept as written; Anki's default CSS is swapped for Nexti's theme. |

## Template syntax

| Feature | Status | Notes |
| --- | --- | --- |
| `{{Field}}`, `{{FrontSide}}` | ✅ | |
| Special fields `{{Tags}}`, `{{Deck}}`, `{{Subdeck}}`, `{{Type}}`, `{{Card}}`, `{{CardFlag}}` | ✅ | |
| Conditionals `{{#Field}}…{{/Field}}`, `{{^Field}}…{{/Field}}` | ✅ | |
| `text:` | ✅ | |
| `hint:` | ✅ | Click to reveal. |
| `furigana:`, `kana:`, `kanji:` | ✅ | `漢字[かんじ]` becomes `<ruby>`. |
| `cloze:`, `cloze-only:` | ✅ | |
| `type:`, `type:cloze:`, `type:nc:` | 🟡 | Input and expected answer render. Marking is owned by the typed-answer redesign. |
| `tts <lang> voices=… speed=…:` | ✅ | Speaks with the system voice (Web Speech API). Autoplays like audio. Voice availability depends on the OS. |
| `edit:` and add-on filters | ➖ | Unknown filters are skipped and the field shows unchanged, as in Anki. |

## Media, maths and playback

| Feature | Status | Notes |
| --- | --- | --- |
| Images | ✅ | Served from the collection's media folder. |
| `[sound:…]` audio | ✅ | Replay button; autoplays when a side appears. The answer side does not replay sounds from `{{FrontSide}}`. |
| `[sound:…]` video (mp4, webm, mkv, mov…) | ✅ | Shown inline with controls and autoplayed (Anki opens an external player). |
| MathJax `\(…\)`, `\[…\]` | ✅ | Converted to MathML in Rust, no MathJax bundle. `\ce{}` (mhchem) is not supported and stays as source. |
| `[$]…[/$]`, `[$$]…[/$$]` | ✅ | Converted to MathML; if that fails, the image Anki generated is used. |
| `[latex]…[/latex]` | 🟡 | Uses the image Anki generated and shipped in the package (same file name). Nexti does not run LaTeX itself. |
| Card JavaScript | ✅ | Runs in a sandboxed frame with no network access. |
| "Don't play audio automatically" and "Skip question when replaying answer" deck options | ✅ | Imported from Anki. The study screen also has an app-wide Autoplay on/off switch. |
| Replay audio | ✅ | `R` in the study screen. |

## Known gaps and follow-ups

- Typed-answer marking: owned by the typed-answer redesign.
- Image occlusion masks stored in pixels rather than fractions of the image (possible in very early 23.10 builds) are not handled.
- Editing deck options (including the audio ones) in Nexti.
- `.apkg` export (M8.1) should write these notes back unchanged.

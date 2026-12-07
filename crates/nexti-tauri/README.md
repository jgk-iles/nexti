# nexti-tauri (spike)

Nexti's desktop app on [Tauri v2](https://v2.tauri.app), built to compare with
the GPUI app in `crates/nexti-desktop`. Both apps open the same collection
file and can run at the same time; changes made in one show up in the other
within a couple of seconds.

- **Rust side** (`src/`): Tauri commands that call `nexti_store::Collection`
  and `nexti-acp`, the same operations the CLI, REST, MCP and GPUI app use.
- **UI** (`ui/`): plain HTML, CSS and JS. No Node, no bundler. Same "Quiet
  focus" tokens and bundled fonts as the GPUI app.
- **Cards**: a sandboxed iframe (`allow-scripts`, no same-origin) loaded from
  the private `nexti://` scheme, with a CSP that blocks all network access.
- **Add screen** (`ui/editor.js`, `src/editor.rs`): write a note with live
  preview while your paired agent works on it beside you. The note is a draft
  kept in the collection (`nexti_store` `draft.rs`), so the agent reads it with
  the `get_editor_note` MCP tool and changes it with `suggest_editor_edit`.
  Its edits show on the fields until you accept (`Tab`) or dismiss (`Esc`)
  them; with Auto mode on they go straight in. `A` opens it, `Ctrl+Enter`
  adds, `Ctrl+Shift+C` makes a cloze, `Ctrl+P` flips the preview, `Ctrl+J`
  opens the agent panel. Deck, note type, tags and sticky fields carry over.
- **Pairing chat**: agent replies are rendered from markdown in Rust
  (`pulldown-cmark`); raw HTML from the agent is shown as text.

## Run it

```sh
cargo build -p nexti-cli          # the agent's tools (`nexti mcp`)
cargo run -p nexti-tauri          # opens your usual collection
cargo run -p nexti-tauri -- /path/to/collection.nexti
NEXTI_THEME=light cargo run -p nexti-tauri
```

The GPUI app is still `cargo run -p nexti-desktop`.

Linux needs WebKitGTK 4.1 and GTK 3 development packages:

- Arch / CachyOS: `sudo pacman -S --needed webkit2gtk-4.1 gtk3 libsoup3 librsvg`
- Debian / Ubuntu: `sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev librsvg2-dev`

It runs natively on Wayland (no XWayland needed). The app turns off WebKit's
DMA-BUF renderer by default because it fails on NVIDIA; set
`WEBKIT_DISABLE_DMABUF_RENDERER=0` to try it. If an NVIDIA Wayland session
still shows a blank window or "Error 71", try `__NV_DISABLE_EXPLICIT_SYNC=1`.

## Keys

Same as the GPUI app: `J`/`K` move, `←`/`→` fold, `Enter` study, `Space`
show answer or Good, `1`–`4` rate, `U` undo, `P` proposals, `C` pair,
`I` import, `Esc` back.

On Proposals, every change in a proposal (each card, edit or new deck) is
listed; the selected one is shown in full on the right, with its card
rendered and old values struck through for edits. `J`/`K` move, `Enter`
accepts the change, `X` rejects it, `Space` flips the preview, `A` accepts
everything.

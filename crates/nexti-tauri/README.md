# nexti-tauri

Nexti's desktop app on [Tauri v2](https://v2.tauri.app). It started as a spike
to compare with the GPUI app in `crates/nexti-desktop`; for now both are kept,
and new desktop features are built here while the GPUI app is frozen. Both
apps open the same collection file and can run at the same time; changes
made in one show up in the other within a couple of seconds.

- **Rust side** (`src/`): Tauri commands that call `nexti_store::Collection`
  and `nexti-acp`, the same operations the CLI, REST, MCP and GPUI app use.
- **UI** (`ui/`): React 19 and TypeScript, built by Vite into `ui/dist`,
  which Tauri embeds. It talks to Rust through `@tauri-apps/api` (`invoke`,
  `listen`). State is one small store (`ui/src/store.ts`); behaviour stays in
  Rust and `ui/src/actions/` only fetches state and forwards keys; screens
  are in `ui/src/screens/`. Same "Quiet focus" tokens and bundled fonts as
  the GPUI app.
- **Cards**: a sandboxed iframe (`allow-scripts`, no same-origin) loaded from
  the private `nexti://` scheme, with a CSP that blocks all network access.
- **Add screen** (`ui/src/screens/Add.tsx`, `src/editor.rs`): write a note with live
  preview while your paired agent works on it beside you. The note is a draft
  kept in the collection (`nexti_store` `draft.rs`), so the agent reads it with
  the `get_editor_note` MCP tool and changes it with `suggest_editor_edit`.
  Its edits show on the fields until you accept (`Tab`) or dismiss (`Esc`)
  them; with Auto mode on they go straight in. `A` opens it, `Ctrl+Enter`
  adds, `Ctrl+Shift+C` makes a cloze, `Ctrl+P` flips the preview, `Ctrl+J`
  opens the agent panel. Deck, note type, tags and sticky fields carry over.
- **Pairing chat**: agent replies are rendered from markdown in Rust
  (`pulldown-cmark`); raw HTML from the agent is shown as text.

## Window chrome per desktop

The sidebar and title bar take the look of the desktop the app runs on
(`src/chrome.rs`, `ui/src/actions/chrome.ts`, `ui/src/styles/chrome.css`); the screens keep Quiet
focus, with the desktop's accent where it has one.

- **KDE Plasma**: KWin's own title bar, sidebar colours from your colour
  scheme (`~/.config/kdeglobals`), and a translucent, blurred sidebar. Blur
  uses `ext-background-effect-v1` (KWin 6.7+), else KDE's older blur protocol
  on Wayland, else `_KDE_NET_WM_BLUR_BEHIND_REGION` on X11. On NVIDIA's
  proprietary driver WebKitGTK drops the first frame of a transparent
  window, so the app nudges the window size once after load to repaint.
- **GNOME**: a libadwaita-style header bar across sidebar and content, with
  window buttons where your button layout puts them. GTK keeps the shadow,
  rounded corners and resize borders. The sidebar stays solid, as in GNOME's
  own apps.
- **macOS**: an overlay title bar with the traffic lights in the sidebar,
  over the system's sidebar vibrancy.
- **Windows 11**: Mica behind the sidebar and title bar, Windows caption
  buttons, content on a raised layer.

On Linux, dark mode and the accent colour come from the XDG settings portal
and follow it live. `NEXTI_CHROME=gnome|kde|macos|windows|plain` forces a
style (on another OS it is drawn by the page alone, for a preview) and
`NEXTI_SIDEBAR=blur|solid` the sidebar.

## Run it

Install the system packages first. Linux needs WebKitGTK 4.1 and GTK 3:

- Arch / CachyOS: `sudo pacman -S --needed webkit2gtk-4.1 gtk3 libsoup3 librsvg`
- Debian / Ubuntu: `sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev librsvg2-dev`

macOS needs the Xcode command line tools; Windows needs WebView2 (built into
Windows 11). Every platform needs [Node.js](https://nodejs.org) 20 or later
to build the UI. Then, from the repository root:

```sh
(cd crates/nexti-tauri/ui && npm ci && npm run build)   # the UI, into ui/dist
cargo install --path crates/nexti-cli      # `nexti`, which a paired agent runs as its tools
cargo run --release -p nexti-tauri         # opens your usual collection
cargo run --release -p nexti-tauri -- /path/to/collection.nexti
NEXTI_THEME=light cargo run -p nexti-tauri
```

Run `npm run build` again after changing the UI; Cargo embeds the new
`ui/dist` on the next build. Without a UI build, the app shows a page saying
how to make one (so `cargo check` and clippy work without Node).

For live reload while working on the UI, run the Vite dev server and point
the app at it:

```sh
cd crates/nexti-tauri
cargo tauri dev --config tauri.dev.json   # starts `npm run dev` in ui/
```

The collection is the first argument, else `$NEXTI_COLLECTION`, else
`~/.local/share/nexti/collection.nexti` (the same file the CLI uses).
`NEXTI_ACP_AGENT="nexti acp-test-agent"` pairs with a scripted agent, for
trying the panel without an account.

It runs natively on Wayland (no XWayland needed). The app turns off WebKit's
DMA-BUF renderer by default because it fails on NVIDIA; set
`WEBKIT_DISABLE_DMABUF_RENDERER=0` to try it. If an NVIDIA Wayland session
still shows a blank window or "Error 71", run it with
`__NV_DISABLE_EXPLICIT_SYNC=1 cargo run --release -p nexti-tauri`.

## Test and package

```sh
(cd ui && npm run typecheck && npm test)   # TypeScript and the UI's unit tests (Vitest)
cargo clippy -p nexti-tauri --all-targets -- -D warnings
cargo test -p nexti-tauri

cargo install tauri-cli --version "^2" --locked
cargo tauri build --config '{"bundle":{"active":true}}'   # from this folder; installers in target/release/bundle/
```

`cargo tauri build` runs `npm ci && npm run build` in `ui/` first
(`beforeBuildCommand`). Bundling is off in `tauri.conf.json` so everyday builds stay fast; the
release workflow turns it on the same way. The installers don't include the
`nexti` command yet, so install it separately for agent pairing.

The GPUI app is still `cargo run -p nexti-desktop`.

## Keys

`J`/`K` move, `←`/`→` fold, `Enter` study, `Space` show answer or Good,
`1`–`4` rate, `U` undo, `A` add, `B` browse, `P` proposals, `Y` history,
`C` pair, `I` import, `E` export, `S` sync, `Esc` back. The bar at the
bottom of each screen shows its keys.

On Proposals, every change in a proposal (each card, edit or new deck) is
listed; the selected one is shown in full on the right, with its card
rendered and old values struck through for edits. `J`/`K` move, `Enter`
accepts the change, `X` rejects it, `Space` flips the preview, `A` accepts
everything.

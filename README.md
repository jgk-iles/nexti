# Nexti

**An open-source, agent-native spaced-repetition app.** Nexti keeps the learning model that makes Anki great (FSRS scheduling, notes, note types, templates, decks, tags) and rebuilds everything around it for a world where you study alongside AI agents.

> Status: pre-alpha. You can import Anki decks, study, add and browse cards, pair with an agent, and sync to your own server, but expect rough edges and format changes. The plan lives in [docs/build-plan.md](docs/build-plan.md).

## What makes it different

- **Agents are first-class.** The desktop app, the REST API, the MCP server and ACP pair-authoring all call the same core operations. Nothing a human can do is closed to an agent, and the reverse.
- **Bring your own agent.** Nexti is an [Agent Client Protocol](https://agentclientprotocol.com) client: connect Claude, Codex, Gemini or any ACP agent and write cards together in the editor.
- **Humans stay in control.** Agent writes arrive as proposals you accept, edit or reject. An opt-in Auto mode lets a trusted agent write directly. Every change records who made it, and undo works across all of them.
- **Scheduling stays deterministic.** FSRS via [fsrs-rs](https://github.com/open-spaced-repetition/fsrs-rs). An LLM never picks your intervals.
- **Fast and native.** A Rust core and a native desktop app on the system webview. No Electron.
- **Your data is yours.** Works fully local with no account. Self-host the server for free, or use optional paid hosting for convenience. Paying never unlocks learning features. Import and export Anki `.apkg` files.

## Layout

```
crates/
  nexti-core      domain model, core operations, FSRS scheduler, card rendering, typed-answer marking
  nexti-store     SQLite storage (desktop local mode and server), history, tokens, sync rows
  nexti-import    Anki .apkg / .colpkg import, and .apkg / full-zip export
  nexti-mcp       MCP tools and resources (stdio, loopback HTTP, and the server's /mcp)
  nexti-acp       ACP client: launch the user's agent and pair with it; ACP Registry
  nexti-sync      sync client: sign in to a server, push and pull
  nexti-server    REST API (OpenAPI), remote MCP with OAuth sign-in, accounts, sync
  nexti-cli       `nexti` command line: import, export, study stats, MCP, proposals, tokens, sync
  nexti-tauri     desktop app (Tauri v2): where new desktop features go
  nexti-desktop   desktop app (GPUI): frozen while the Tauri app is evaluated
fixtures/
  public/         synthetic Anki packages used by the import tests
  private/        your own collections for local testing (git-ignored)
docs/
  build-plan.md       MVP milestones, issues and open decisions
  linux.md            Linux packages, Wayland and NVIDIA notes
  self-hosting.md     running the server: Docker, HTTPS, systemd, backups
  anki-import.md      what an Anki import keeps, skips and changes
  anki-note-types.md  which Anki note types and template features render
  typed-answers.md    how typed answers are marked
  openapi.json        the REST API spec (also served at /v1/openapi.json)
```

There are two desktop apps for now. Both open the same collection file and can run side by side. New desktop features (the Add screen, Browse, image occlusion editing, typed answers, the agent list) are built in **nexti-tauri**; the GPUI app in `nexti-desktop` is frozen until we decide which one to keep. Each crate has a short README.

## Building and running

### 1. Rust

Install [rustup](https://rustup.rs). The toolchain is pinned to Rust **1.100** in `rust-toolchain.toml` (it matches the Zed revision GPUI comes from), and rustup downloads it the first time you build in this folder.

```sh
# Arch / CachyOS (if pacman says rustup conflicts with rust: sudo pacman -R rust first)
sudo pacman -S --needed rustup base-devel git
rustup default stable
git clone https://github.com/jgk-iles/nexti && cd nexti
```

The command line, server and libraries build with nothing else installed. The desktop apps need the system packages below.

### 2. System packages for the desktop app

The Tauri app needs WebKitGTK 4.1 and GTK 3:

```sh
# Arch / CachyOS
sudo pacman -S --needed webkit2gtk-4.1 gtk3 libsoup3 librsvg
# Debian / Ubuntu
sudo apt install build-essential libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev librsvg2-dev
```

macOS needs the Xcode command line tools; Windows needs the MSVC build tools and WebView2 (built into Windows 11). The Tauri app's UI is React + TypeScript, so building it also needs [Node.js](https://nodejs.org) 20 or later (with npm) on every platform. The GPUI app needs more (Vulkan, xcb, Wayland libraries): see [docs/linux.md](docs/linux.md).

### 3. Run it

```sh
cargo install --path crates/nexti-cli      # the `nexti` command, on your PATH
nexti import ~/Downloads/some-deck.apkg    # optional: start from an Anki deck
(cd crates/nexti-tauri/ui && npm ci && npm run build)   # the desktop app's UI
cargo run --release -p nexti-tauri         # the desktop app
```

The app opens your usual collection (`~/.local/share/nexti/collection.nexti` on Linux, or `$NEXTI_COLLECTION`). Pass a path to open another one: `cargo run --release -p nexti-tauri -- path/to/collection.nexti`. `NEXTI_THEME=light` picks the light theme. The `nexti` command must be installed (or sit next to the app) for agent pairing, because the agent launches it as its tool server.

**NVIDIA on Wayland.** The app turns off WebKit's DMA-BUF renderer by default because it fails on NVIDIA. If you still get a blank window or "Error 71", start it with:

```sh
__NV_DISABLE_EXPLICIT_SYNC=1 cargo run --release -p nexti-tauri
```

The GPUI app is `cargo run --release -p nexti-desktop` (see [docs/linux.md](docs/linux.md); on Wayland it runs through XWayland).

### In the desktop app

Keys are shown at the bottom of each screen. The main ones: `Enter` study the selected deck, `Space` show the answer, `1`–`4` rate (FSRS schedules), `U` undo, `A` add, `B` browse, `P` proposals, `Y` history, `C` pair with an agent, `I` import, `E` export, `S` sync.

- **Add** (`A`): write a note with a live preview. Deck, note type, tags and sticky fields carry over; `Ctrl+Shift+C` makes a cloze, `Ctrl+Enter` adds. Pick an Image Occlusion note type to draw masks on an image. A paired agent can suggest edits to the note you're writing; `Tab` accepts, `Esc` dismisses.
- **Typed answers**: cards with `{{type:Field}}` are marked for you, forgiving case, punctuation, accent slips and small typos, and accepting alternatives such as `hello; hi`. Switch to Anki's exact comparison with `nexti typing --mode exact` (`--accents strict` makes accent slips wrong). Details: [docs/typed-answers.md](docs/typed-answers.md).
- **Note types**: Basic, reversed, optional reversed, type-in, Cloze, Image Occlusion and custom note types all render; [docs/anki-note-types.md](docs/anki-note-types.md) has the full list of template features.

### Command line

`nexti --help` lists everything. A few examples:

```sh
nexti decks                              # what's due today
nexti search "deck:Japanese is:due"      # Anki search syntax
nexti stats                              # retention, workload forecast, counts
nexti optimize --save                    # train FSRS on your reviews
nexti history                            # who changed what; nexti undo <id>
nexti proposals                          # what agents proposed; accept/reject <id|all>
nexti export deck.apkg                   # see Export below
```

Every command takes `--collection PATH` (or `$NEXTI_COLLECTION`).

### Server

```sh
cargo run --release -p nexti-server -- path/to/collection.nexti   # http://127.0.0.1:7878/health
```

For accounts, Docker and HTTPS see [Running a server for several people](#running-a-server-for-several-people) below and [docs/self-hosting.md](docs/self-hosting.md). The short version with Docker:

```sh
docker build -t nexti-server .
docker run -d --name nexti -p 7878:7878 -v nexti-data:/data nexti-server
docker exec -it nexti nexti-server user add joe     # passwords need 8+ characters
```

### Tests and checks

These must pass before a PR (CI runs them on Linux, and checks both desktop apps on macOS and the Tauri app on Linux):

```sh
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test                                         # everything except the desktop apps
(cd crates/nexti-tauri/ui && npm ci && npm run typecheck && npm test && npm run build)
cargo clippy -p nexti-tauri --all-targets -- -D warnings && cargo test -p nexti-tauri
cargo check -p nexti-desktop                       # needs the GPUI packages
```

Plain `cargo build`/`cargo test` skip the two desktop crates (they are left out of the workspace's default members), so headless machines and CI don't need windowing libraries. To check your own Anki collection imports cleanly, put it in `fixtures/private/` (git-ignored) and run `cargo test -p nexti-import private_collections -- --nocapture`.

### Release builds

Pushing a `v*` tag runs `.github/workflows/release.yml`: `nexti` and `nexti-server` archives for Linux, macOS and Windows, desktop installers from the Tauri app (`.deb`, AppImage, `.dmg`, NSIS), the `ghcr.io/jgk-iles/nexti-server` image, and a GitHub pre-release with `openapi.json`. Running the workflow by hand builds everything without publishing. To make installers locally:

```sh
cargo install tauri-cli --version "^2" --locked
cd crates/nexti-tauri && cargo tauri build --config '{"bundle":{"active":true}}'
# builds the UI first (npm ci && npm run build in ui/); output in target/release/bundle/
```

GPUI is taken from a pinned Zed commit, because the `gpui` crate on crates.io (0.2.2) is frozen and no longer builds; we'll switch once Zed publishes the standalone crate.

## Letting an agent add cards (MCP)

`nexti mcp` is a local MCP server over stdio. Point any MCP client at it, for example Claude Code:

```sh
cargo install --path crates/nexti-cli          # puts `nexti` on your PATH
claude mcp add nexti -- nexti mcp
```

or in a JSON MCP config (Claude Desktop and others):

```json
{ "mcpServers": { "nexti": { "command": "nexti", "args": ["mcp"] } } }
```

Tools: `list_decks`, `list_note_types`, `search_notes`, `search_syntax`, `stats`, `review_calendar`, `why_due`, `get_note`, `add_notes`, `create_deck`, `update_note`, `preview_card`, `get_note_type`, `preview_note_type_edit`, `edit_note_type`, `image_occlusion_field`, `add_image_occlusion_note_type`, `get_change`, `list_proposals`, `history`, `undo_changes`, and a review session: `review_next` (question only), `review_reveal` (the back) and `review_answer` (records the rating the user agrees to; FSRS schedules). Read-only resources: `nexti://schema`, `nexti://search-syntax`, `nexti://stats`, `nexti://decks`. Agents' writes don't touch the collection directly: they become proposals that you accept or reject in the desktop app (press **P**) or with `nexti proposals [accept|reject <id|all>]`. Adding notes to a deck that doesn't exist yet proposes the deck too. The app picks up new proposals while it's open.

For clients that speak Streamable HTTP, `nexti mcp --http 127.0.0.1:7879` serves the same tools at `http://127.0.0.1:7879/mcp` (loopback only, since it has no authentication). On a server, `nexti-server` serves them at `/mcp` for any client with an API token (see below); the token's scopes and deck limits apply.

## Export

`nexti export deck.apkg` writes an Anki package of the whole collection (or one deck with `--deck`, and without due dates or history with `--no-scheduling`, for sharing). Notes keep their Anki ids and guids, so importing into the Anki collection they came from updates them rather than adding copies. `nexti export --full backup.zip` writes Nexti's open format: `collection.json` with everything (decks, presets, note types, notes, cards, reviews, the change log), `collection.sqlite` and the media. Both are in the app (press **E** on the deck list) and at `GET /v1/export`.

## REST API

`nexti-server <collection>` serves the API on `127.0.0.1:7878` (change with `NEXTI_ADDR`). Every `/v1` call needs a token:

```sh
nexti token create "my script" --scopes read,add --decks Japanese   # prints the secret once
curl -H "Authorization: Bearer nxt_…" localhost:7878/v1/decks
```

Scopes are `read`, `add`, `edit` and `review`; `--decks` limits a token to some decks and their subdecks. A token's writes arrive as proposals unless you pass `--auto` (or tick "Apply its changes without review" under API tokens in the app). Requests are limited per token (`NEXTI_RATE_LIMIT`, default 300 a minute). The OpenAPI spec is at `/v1/openapi.json`.

## Running a server for several people

The short version is `docker compose up -d`; [docs/self-hosting.md](docs/self-hosting.md) covers Docker, HTTPS, systemd, settings and backups.

`nexti-server --data /srv/nexti` keeps an account list and one collection per person under that folder. Add people with `nexti-server --data /srv/nexti user add joe` (the password comes from `NEXTI_PASSWORD` or stdin). Without `--data`, the server serves one collection and `NEXTI_PASSWORD` is its sign-in password.

People and apps can sign in for a token with `POST /v1/auth/login`. Agents that support MCP sign-in (Claude, for example) only need the server's address: point them at `https://your-server/mcp` and they open a Nexti sign-in page, where you choose what the agent may do. Each sign-in creates an ordinary API token named after the agent, so you can see and revoke it under API tokens. Set `NEXTI_PUBLIC_URL` when the server sits behind a proxy.

## Sync

In the desktop app, open **Sync** (or press S on the deck list), enter the server address, your user name and password, and press Connect. From the command line, `nexti sync connect https://your-server --user joe` does the same: it signs in, connects the local collection and uploads it. After that, `nexti sync` syncs and `nexti sync status` shows where things stand. Another device that connects to the same account downloads everything, media included.

Every change is recorded as it is written, so imports, study, undo and agent changes all sync. When two devices edit the same thing, the later edit wins. For notes this is decided field by field, so edits to different fields on two devices both survive. The other edit stays in history. Proposals sync too, so you can accept an agent's proposal on any device.

## History and undo

Every change is logged with who made it: you, an agent, or a token. See it in the app (press **Y**) or with `nexti history`, and undo with the Undo button, `nexti undo <id>…` or `nexti undo --last N`. An undo is refused when a later change touched the same notes or cards, so you never lose later work by accident; undo that one too. Imports can't be undone yet. Agents can undo too, but like any other agent write it arrives as a proposal.

## Pairing with your own agent (ACP)

In the desktop app, press **C** (or "Pair with an agent") to chat with your own agent while it writes cards. Nexti launches the agent over the [Agent Client Protocol](https://agentclientprotocol.com) and hands it Nexti's MCP tools, so whatever it adds shows up as proposals beside the chat for you to accept or reject. It runs on your computer under your own sign-in.

- **Claude**: needs Node.js (`npx`) and a Claude Code sign-in (run `claude` once) or `ANTHROPIC_API_KEY`; uses `@agentclientprotocol/claude-agent-acp`.
- **Gemini**: needs the `gemini` CLI.
- **More agents** (Tauri app): add any agent listed in the [ACP Registry](https://agentclientprotocol.com) (Codex and others), or a custom command line, from the agent list in the pairing panel. Added agents are kept per computer in the app's config folder.
- **Any ACP agent**: set `NEXTI_ACP_AGENT="command args"`. `NEXTI_ACP_AGENT="nexti acp-test-agent"` is a scripted agent for trying the panel without an account.

The `nexti` command must be installed (`cargo install --path crates/nexti-cli`) or sit next to the app, since the agent launches it as its tool server.

## Working on Nexti with agents

This repository is built to be worked on by coding agents as well as people. See [AGENTS.md](AGENTS.md) for conventions and [CONTRIBUTING.md](CONTRIBUTING.md) for how to contribute (commits are signed off under the DCO).

## License

Nexti is free software, licensed under the [GNU Affero General Public License v3.0 or later](LICENSE). If you run a modified version as a network service, the AGPL requires you to offer its source to your users.

Nexti is an independent project and is not affiliated with Anki or Ankitects. "Anki" is a trademark of its owners.

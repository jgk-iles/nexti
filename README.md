# Nexti

**An open-source, agent-native spaced-repetition app.** Nexti keeps the learning model that makes Anki great (FSRS scheduling, notes, note types, templates, decks, tags) and rebuilds everything around it for a world where you study alongside AI agents.

> Status: pre-alpha. Nothing here is usable yet. The plan lives in [docs/build-plan.md](docs/build-plan.md).

## What makes it different

- **Agents are first-class.** The desktop app, the REST API, the MCP server and ACP pair-authoring all call the same core operations. Nothing a human can do is closed to an agent, and the reverse.
- **Bring your own agent.** Nexti is an [Agent Client Protocol](https://agentclientprotocol.com) client: connect Claude, Codex, Gemini or any ACP agent and write cards together in the editor.
- **Humans stay in control.** Agent writes arrive as proposals you accept, edit or reject. An opt-in Auto mode lets a trusted agent write directly. Every change records who made it, and undo works across all of them.
- **Scheduling stays deterministic.** FSRS via [fsrs-rs](https://github.com/open-spaced-repetition/fsrs-rs). An LLM never picks your intervals.
- **Fast and native.** A Rust core and a [GPUI](https://www.gpui.rs) desktop app. No Electron.
- **Your data is yours.** Works fully local with no account. Self-host the server for free, or use optional paid hosting for convenience. Paying never unlocks learning features. Import and export Anki `.apkg` files.

## Layout

```
crates/
  nexti-core      domain model, core operations, FSRS scheduler
  nexti-store     SQLite storage (desktop local mode and server)
  nexti-import    Anki .apkg / .colpkg import and export
  nexti-server    REST API (OpenAPI), remote MCP endpoint, sync
  nexti-cli       `nexti` command line: import, decks, local MCP server, proposals
  nexti-acp       ACP client: launch the user's agent and pair with it
  nexti-desktop   GPUI desktop app: study, browse, edit, ACP pairing
fixtures/
  public/         synthetic Anki packages used by the import tests
  private/        your own collections for local testing (git-ignored)
docs/
  build-plan.md   MVP milestones, issues and open decisions
  anki-import.md  what an Anki import keeps, skips and changes
```

## Building

Requires Rust 1.100, pinned in `rust-toolchain.toml` to match the Zed revision GPUI comes from (rustup picks it up automatically).

```sh
cargo test                     # core, store, import, server, cli (headless)
cargo run -p nexti-cli -- import deck.apkg   # import an Anki package, print a fidelity report
cargo run -p nexti-server      # http://127.0.0.1:7878/health
cargo run -p nexti-desktop     # desktop app: deck list, import, study; needs GPU/windowing libs
cargo run -p nexti-desktop -- path/to/collection.nexti   # open a specific collection
```

GPUI is taken from a pinned Zed commit, because the `gpui` crate on crates.io (0.2.2) is frozen and no longer builds; we'll switch once Zed publishes the standalone crate. The desktop crate is left out of the default workspace members so headless builds and CI don't need windowing libraries. On Linux see [docs/linux.md](docs/linux.md) for the packages (Arch/CachyOS and Ubuntu) and Wayland notes; on macOS it needs Xcode and the Metal toolchain.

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

Tools: `list_decks`, `list_note_types`, `search_notes`, `search_syntax`, `stats`, `why_due`, `get_note`, `add_notes`, `create_deck`, `update_note`, `preview_card`, `image_occlusion_field`, `add_image_occlusion_note_type`, `get_change`, `list_proposals`, `history`, `undo_changes`, and a review session: `review_next` (question only), `review_reveal` (the back) and `review_answer` (records the rating the user agrees to; FSRS schedules). Read-only resources: `nexti://schema`, `nexti://search-syntax`, `nexti://stats`, `nexti://decks`. Agents' writes don't touch the collection directly: they become proposals that you accept or reject in the desktop app (press **P**) or with `nexti proposals [accept|reject <id|all>]`. Adding notes to a deck that doesn't exist yet proposes the deck too. The app picks up new proposals while it's open.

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
- **Any ACP agent**: set `NEXTI_ACP_AGENT="command args"`. `NEXTI_ACP_AGENT="nexti acp-test-agent"` is a scripted agent for trying the panel without an account.

The `nexti` command must be installed (`cargo install --path crates/nexti-cli`) or sit next to the app, since the agent launches it as its tool server.

## Working on Nexti with agents

This repository is built to be worked on by coding agents as well as people. See [AGENTS.md](AGENTS.md) for conventions.

## License

Nexti is free software, licensed under the [GNU Affero General Public License v3.0 or later](LICENSE). If you run a modified version as a network service, the AGPL requires you to offer its source to your users.

Nexti is an independent project and is not affiliated with Anki or Ankitects. "Anki" is a trademark of its owners.

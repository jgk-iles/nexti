# Nexti MVP build plan

Source of truth for scope: the scoping doc (Claude Doc, "Scoping: a modern, agent-native Anki successor", 6 December 2026). This plan turns its MVP column into ordered milestones and issues. Each `M#.#` item below is a GitHub issue under the matching milestone.

## The MVP in one line

Joe's Anki collection imported intact, studied daily with FSRS in a fast native GPUI desktop app, with agents working through the REST API, MCP and ACP pairing from day one. **Gate: Joe studies on it daily.**

## Decisions this plan builds on

| Area | Decision | Status |
| --- | --- | --- |
| Model | Open source; everything works self-hosted for free; paid = managed hosting for convenience only | Decided |
| License | AGPL-3.0-or-later across all crates | Decided (#1) |
| Contributions | Developer Certificate of Origin (`Signed-off-by` on each commit), no CLA; see [CONTRIBUTING.md](../CONTRIBUTING.md) | Decided (8 Dec 2026) |
| Review rating | Anki's four buttons (Again, Hard, Good, Easy) are the default. Other rating modes are opt-in per user choice; first is **Auto**, where the typed-answer marker decides pass or fail (cards that ask for a typed answer, mainly cloze). Intervals stay FSRS only | Decided (8 Dec 2026), built in #87 |
| Server database | SQLite, one database file per user on the server | Decided (#2) |
| Card rendering | One system webview (wry) for the card area only, native GPUI for everything else; card HTML rendered in `nexti-core`; deck JS sandboxed, network off by default ([spike](spikes/d3-card-rendering.md)) | Decided (#3) |
| Sync | Server-authoritative ordered change log of ChangeSets; field-level last-writer-wins with the losing edit kept in history; append-only review log | Decided (#4) |
| Stack | Rust core and server; GPUI desktop as the main client (option B) | Leaning, built on here |
| Data | Cloud-first with offline clients, plus a no-account local mode where the desktop runs the core on-device | Decided |
| Clients | GPUI desktop first (hosts ACP); thin web client in phase 2; mobile later | Decided |
| Agents | Writes are proposals by default; opt-in Auto mode; every change records its actor | Decided |
| Anki compatibility | .apkg import and export; no live sync with Anki | Suggested, assumed here |
| Scheduler | FSRS-6 via fsrs-rs now (fsrs-rs 7 defaults to FSRS-7, so we pin FSRS-6 parameters); FSRS-7 when stable | Decided |

## Open decisions (tracked as issues in M0)

D1 (license), D2 (server database), D3 (card rendering) and D4 (sync model) are decided; see the table above.

## Milestones

Order follows dependencies and the top risk (import fidelity) first. Rough sizes assume one main developer working with coding agents.

### M0 · Foundations (≈1 week)
- **M0.1** Workspace scaffold, CI, AGENTS.md *(done in the first commit)*
- **M0.2** Decide license (D1) *(decided: AGPL-3.0-or-later)*
- **M0.3** Decide server database (D2) *(decided: SQLite per user)*
- **M0.4** Spike: render Anki card HTML in a GPUI window (D3), using a few real templates including cloze and MathJax *(decided: system webview for the card area)*
- **M0.5** Design the sync model and write it up (D4) *(decided: ordered change log)*

### M1 · Import fidelity (≈2–3 weeks)
- **M1.1** Read .apkg/.colpkg packages: detect `anki21b` (zstd), `anki21` and `anki2` collections
- **M1.2** Map Anki decks, note types (fields, templates, CSS, cloze) and notes into Nexti
- **M1.3** Import cards with scheduling state and full review history (revlog), including FSRS memory state when present
- **M1.4** Import media files and rewrite references
- **M1.5** Import CLI (`nexti import <file>`) with a fidelity report (counts, anything skipped and why)
- **M1.6** Fixture corpus of public shared decks plus Joe's own collection (kept private, git-ignored) with round-trip tests

### M2 · Study loop (≈2 weeks)
- **M2.1** Queue builder: new, learning, review, relearning; daily limits; bury siblings
- **M2.2** Answer a card: FSRS scheduling, revlog entry, undo
- **M2.3** GPUI study screen: calm, keyboard-first, one obvious next action (uses the M0.4 renderer)
- **M2.4** Deck list with due counts
- **M2.5** FSRS parameter optimizer from review history; desired-retention setting
- **M2.6** Plain-language "why is this due" and a basic retention/workload view

### M3 · Browse and edit (≈2 weeks)
- **M3.1** Anki-style search syntax parser and query engine
- **M3.2** GPUI browser: table of notes/cards, search, multi-select actions (move, tag, suspend, flag)
- **M3.3** Note editor with live card preview
- **M3.4** Note type and template editor with live preview
- **M3.5** Change log with per-change and bulk undo, showing the actor

### M4 · Public REST API (≈2 weeks)
- **M4.1** `/v1` REST API over core operations (decks, note types, notes, cards, search, review)
- **M4.2** OpenAPI spec generated from code, published with each release
- **M4.3** Scoped tokens (read-only, add-only, deck-limited) and rate limits
- **M4.4** Proposals: dry-run, propose, apply; idempotency keys for bulk writes
- **M4.5** Proposal review in the desktop app: diff, accept, edit, reject; Auto mode toggle per agent/token

### M5 · MCP server (≈1–2 weeks)
- **M5.1** MCP tools and resources mapped to core operations (rmcp), with read-only resources for schema, search syntax and stats
- **M5.2** Local MCP server in the desktop app for local mode (stdio and localhost HTTP)
- **M5.3** Remote MCP endpoint on the server (Streamable HTTP, OAuth)
- **M5.4** Agent review session tools (show question, take an answer, suggest a grade); scheduling stays FSRS

### M6 · ACP pair-authoring (≈2 weeks)
- **M6.1** ACP client in the desktop app: discover/configure agents (ACP Registry), launch over stdio
- **M6.2** Pass Nexti's MCP tools to the agent; route its writes through proposals
- **M6.3** Permission prompts in the UI (allow once/always, reject once/always), auto-answered from settings
- **M6.4** Pairing panel beside the note editor: chat, live drafts, accept/reject inline

### M7 · Server and sync (≈2–3 weeks)
- **M7.1** Server accounts and auth (self-host first: single user, then multi-user)
- **M7.2** Sync protocol per D4: push ChangeSets, pull change feed, media sync
- **M7.3** Desktop: connect a local collection to a server and upload it
- **M7.4** Self-host packaging: single binary and a Docker image, with docs

### M8 · Export and MVP gate (≈1 week)
- **M8.1** .apkg export for round-tripping back to Anki
- **M8.2** Open full export (JSON + SQLite)
- **M8.3** Release builds for macOS, Windows and Linux
- **M8.4** MVP gate: Joe studies on Nexti daily for two weeks; triage what blocks it

## After the MVP (from the scoping doc)

Phase 2: thin web client for study, native iOS/Android on the shared core, image occlusion/TTS/audio, semantic search, AnkiConnect-compatible shim on localhost:8765, webhooks. Later: shared decks, built-in AI as a paid convenience, ACP in the browser over the remote transport, classrooms, a plugin system.

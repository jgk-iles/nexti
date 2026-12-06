# Importing from Anki

`nexti import <file.apkg|file.colpkg>` brings an Anki package into a Nexti
collection and prints a fidelity report: counts found and imported for every
kind of object, then every item that was skipped or changed, with the reason
and a few examples. Nothing is dropped silently. `--dry-run` shows the report
without writing; `--json` prints it as JSON.

The import is one transaction (all or nothing) and is recorded in the change
log as one `ChangeSet` with an `Op::Import` summary, made by `Actor::User`.

## Formats

| Package member | Anki version | Notes |
| --- | --- | --- |
| `collection.anki21b` | 2.1.50+ default | zstd-compressed SQLite, schema 18; media manifest and files zstd-compressed |
| `collection.anki21` | 2.1 "legacy" export | plain SQLite, schema 11, JSON media map |
| `collection.anki2` | 2.0 | as above; only used when nothing newer is in the package (modern packages carry a placeholder `collection.anki2`) |

## How things map

| Anki | Nexti | Notes |
| --- | --- | --- |
| Deck | `Deck` | Same `::` path, description kept. Merged into an existing deck with the same name. |
| Filtered deck | skipped | Its cards go back to their home decks with their real due dates. Filtered decks come later. |
| Empty built-in "Default" deck | skipped | Imported when any card is in it. |
| Deck options preset | `DeckConfig` | Daily limits, steps, desired retention, FSRS parameters (FSRS-6 preferred, older sets kept and flagged), burying, leech settings. Unused presets are skipped. |
| Note type | `NoteType` | Fields (with editor options), templates (with browser templates and deck override), CSS, sort field, LaTeX settings. |
| Note | `Note` | Fields and tags verbatim, guid kept. A note whose guid is already in the collection is left alone, with its cards and reviews. |
| Card | `Card` | State (new/learning/review/relearning) and queue (active/suspended/buried) kept separately; due date, new position, interval, ease, reps, lapses, steps left, FSRS memory state, per-card desired retention, last review time, flag. |
| Review log | `Review` | Every entry: time, button, kind, intervals, ease, time taken. Entries for cards deleted in Anki are skipped (counted). |
| Media | media folder | Same filenames, byte for byte. Renamed only if unsafe on some OS or if a different file already has the name; references in fields, templates and CSS are rewritten. Notes pointing at files missing from the package are flagged. |

Due dates: Anki stores review due dates as day numbers counted from the
collection's creation; Nexti stores the moment that day starts (Anki's day
rollover), so nothing about scheduling changes. Learning cards keep their exact
due time.

Anki ids are kept in a `source_ids` table so re-imports and a later export back
to Anki (M8.1) can recognise objects. Nexti ids for notes, cards and reviews are
UUIDv7s built from the Anki creation time, so ordering by id still means
ordering by when a card was added.

## Testing with real collections

Put `.apkg`/`.colpkg` files in `fixtures/private/` (git-ignored, never
committed) and run `cargo test -p nexti-import private_collections -- --nocapture`
to import each one and see its report. The public fixtures are described in
[fixtures/public/README.md](../fixtures/public/README.md).

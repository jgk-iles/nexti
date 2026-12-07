# nexti-import

Anki package import and export.

- Import: `.apkg` and `.colpkg` in all of Anki's layouts (`collection.anki2`, `.anki21`, zstd `.anki21b`), with an `ImportReport` of anything skipped or changed. What it keeps: [docs/anki-import.md](../../docs/anki-import.md).
- Export (`export.rs`): `.apkg` (schema 11, keeping Anki ids and guids so re-importing updates notes) and Nexti's full zip (`collection.json`, a SQLite copy and the media).

Tests run against the synthetic packages in [fixtures/public](../../fixtures/public). To try your own collection, put it in `fixtures/private/` (git-ignored, never commit it):

```sh
cargo test -p nexti-import
cargo test -p nexti-import private_collections -- --nocapture
```

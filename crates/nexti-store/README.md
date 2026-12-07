# nexti-store

SQLite storage (one file per collection, `rusqlite` with bundled SQLite). The same schema backs the desktop apps' local mode and the server, which keeps one file per user. Media sit next to the file in `<collection>.media/`.

`Collection` is the handle the apps use. Core operations record their `ChangeSet` in the same transaction as the rows they touch, so history and data never disagree. Also here: history and undo (`history.rs`), proposals and agent settings (`agent.rs`), API tokens (`tokens.rs`), browse queries (`browse.rs`), stats, Add-screen drafts, and the sync change log (`sync.rs`: triggers record every row change; push and pull merge field by field for notes).

```sh
cargo test -p nexti-store
```

# nexti-core

The domain model and the one set of operations that every surface (desktop apps, CLI, REST, MCP, ACP pairing) goes through. No I/O: storage lives in `nexti-store`.

- `model.rs`, `ops.rs`: notes, cards, decks, note types, presets, and the `ChangeSet` + `Actor` that every write is made of. `ops::effective_mode` decides whether an agent's or token's write is applied or proposed.
- `scheduler.rs`, `optimizer.rs`: FSRS via `fsrs` (FSRS-6 parameters). Scheduling is FSRS only.
- `render.rs`, `render/`: card HTML from Anki templates (cloze, LaTeX/MathJax, image occlusion masks, `{{type:}}`), the same on every surface. Coverage: [docs/anki-note-types.md](../../docs/anki-note-types.md).
- `typing.rs`: marking typed answers ([docs/typed-answers.md](../../docs/typed-answers.md)).
- `search.rs`: Anki search syntax. `study.rs`: the study queue. `occlusion.rs`, `draft.rs`: image occlusion shapes and Add-screen drafts.

```sh
cargo test -p nexti-core
```

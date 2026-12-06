# Public import fixtures

Synthetic Anki packages for `nexti-import` tests. Every note, media file and
review in them is made up, so they are safe to commit. They are written by
Anki's own library (`anki` 26.09.5 on PyPI) through [`generate.py`](generate.py),
so the bytes match what real Anki exports.

| File | Collection | What it covers |
| --- | --- | --- |
| `sample-modern.apkg` | `collection.anki21b` (zstd, schema 18) | protobuf note types/decks/presets, zstd media manifest and files |
| `sample-modern.colpkg` | `collection.anki21b` | whole-collection backup layout |
| `sample-legacy.apkg` | `collection.anki21` (schema 11) | JSON note types/decks/presets in `col`, JSON media map |
| `sample-anki2.apkg` | `collection.anki2` (schema 11) | Anki 2.0 layout: no `meta`, no placeholder collection |

Contents, identical in every package:

- Decks `Science::Physics` (with a description and its own FSRS preset),
  `Japanese::Vocab`, `Default`, and a filtered deck `Filtered::Biology` holding
  the two cloze cards from `Science::Physics`.
- Note types: stock Basic, Basic (and reversed card) and Cloze, plus a custom
  "Vocab (Nexti fixture)" with four fields, two templates and custom CSS.
- 8 notes, 13 cards: HTML, MathJax, cloze with hints, `furigana:` filters,
  nested tags, `<img>` and `[sound:]` media references.
- 3 media files, one named `日本 語.png` (space and non-ASCII).
- 6 reviews with FSRS memory state; one suspended card and one flagged card.

Regenerate after changing `generate.py`:

```sh
python3 -m venv /tmp/anki-venv
/tmp/anki-venv/bin/pip install anki==26.9.5
/tmp/anki-venv/bin/python -I fixtures/public/generate.py fixtures/public
```

Ids and timestamps change on every run, so tests check structure and counts,
not exact ids. Real collections, including Joe's, go in `fixtures/private/`
(git-ignored); see the import tests for how they are picked up.

# Typed answers

How Nexti marks what you type into a `{{type:…}}` card. Code:
`crates/nexti-core/src/typing.rs`.

## Why change Anki's comparison

Anki compares character by character and paints every difference green,
red or grey. A missing accent, a capital letter or a dropped `¿` looks the
same as a wrong word, and you still have to judge the answer yourself.
Duolingo and Memrise mark the answer for you and forgive the slips a teacher
would: case and punctuation never count, accent slips and small typos pass
with a note, and alternative answers are accepted.

## Rules (forgiving mode, the default)

| You type (answer `canción`, etc.) | Result |
| --- | --- |
| `canción`, `Canción`, `canción.` | **Correct** (case, punctuation and spaces never count) |
| `cancion` | **Correct · mind the accents**: the slip is highlighted; `ñ`/`n` counts as an accent |
| `bibloteca` for `biblioteca` | **Correct · small typo**: one slip in 6–14 letters, two in 15+, swaps count as one |
| `pero` for `perro` | **Not quite**: answers of 5 letters or fewer must be exact, so a typo can't make another word |
| `me gusta el te` for `Me gustaría un café` | **Not quite**: what you typed is struck through, the words you missed are highlighted |

Answers can list alternatives, matching what deck authors already write:

- `hello; hi` or `hello | hi`: either whole answer;
- `(yo) hablo`: words in brackets are optional;
- `él/ella habla`: either word (only slashes between letters, so `1/2` stays a fraction).

## Settings

`nexti typing --mode forgiving|exact --accents lenient|strict|ignore`

- `--accents strict`: an accent slip is still pointed out, but marked wrong.
- `--accents ignore`: accents aren't checked (what Anki's `{{type:nc:…}}` does per card; Nexti honours `type:nc` too).
- `--mode exact`: Anki's comparison, every character must match.

## Rating

The result suggests a rating: **Good** when accepted, **Again** when not. The
study screen preselects that button, so `Enter` or `Space` takes it; `1`–`4`
still choose freely. Intervals come only from FSRS. The verdict is kept
separate from the suggestion so other rating modes can sit on top.

Decided 8 December 2026: Anki's four buttons stay the default rating mode.
Other modes are opt-in, and the first is **Auto**: on cards that ask for a
typed answer (mainly cloze), the marker's verdict is the rating, so a
correct answer counts as Good and a wrong one as Again, with no button
press. Intervals still come only from FSRS.

## Surfaces

- Core: `typing::grade` and `RenderedCard::answer_with_typed`.
- Tauri study screen: the card reports what you type; revealing marks it.
- MCP (`nexti-mcp`): `review_reveal` takes the user's `typed` answer and returns the verdict and suggested rating; `mark_typed_answer` marks any expected/typed pair.
- CLI: `nexti typing` for the settings. REST gets it with the `/v1` API (M4.1).
- The GPUI app is frozen and still shows the plain answer.

# Study feedback: sound, motion and the session summary

Reviews should feel good without changing what is scheduled. Everything here
is presentation or read-only: FSRS intervals never depend on it.

Research, the demo and the decisions behind this are in the project's doc
"Making Nexti reviews feel rewarding".

## In the desktop app (crates/nexti-tauri/ui)

- **Sound** (`src/feedback/sound.ts`): synthesised with Web Audio, no files.
  Each card is one phrase on one root note: showing the answer (or the
  typed-answer verdict) plays the first half and the rating completes it.
  Again is a soft low tap, Hard a single note, Good adds a fifth, Easy a fifth
  and an octave. A correct typed answer plays root and major third, so Good
  completes a major chord; an accent slip or typo plays an open second;
  wrong plays the same low tap as Again. Nothing is harsh, so Again never
  sounds like a penalty, and Good and Easy stay close so Easy is not a prize.
- **Run ladder** (`src/feedback/run.ts`): the root is the run's rung on a
  ten-note pentatonic scale. Good and Easy step up, Hard holds, Again goes
  back to the bottom. Ten in a row plays a flourish, the ten dots in the
  header bounce and the climb starts again. Undo restores the run.
- **Motion**: the card lifts away and the next settles in (120ms), the rating
  button gives under the click, and after a typed verdict the suggested
  button glows once. Reduced motion (the OS setting or the Feedback menu)
  keeps fades and drops movement.
- **Session end** (`src/components/SessionEnd.tsx`): a ring fills once and a
  chord plays, then answers and time, cards now lasting over a month, cards
  due tomorrow, the longest run, the three cards whose stability grew most,
  and this week's study days against a goal of 5. A missed day is an empty
  dot; nothing resets.
- **Feedback menu** in the study header: sound Off, Soft (default) or Full,
  run ladder, session summary and reduce motion. Stored per device in
  localStorage (`nexti.feedback`), like the autoplay mute.

## Session summary (all surfaces)

`nexti_core::summary::session_summary` reads the review log (the FSRS
stability logged with each answer) and the deck's cards. It is exposed as:

- `Collection::session_summary(deck, since, now)` in nexti-store
- Tauri command `session_summary { deck, sinceMs }`
- REST `GET /v1/review/summary?deck=…&since=<RFC 3339>` (read scope)
- MCP tool `session_summary { deck, since }` (read scope)

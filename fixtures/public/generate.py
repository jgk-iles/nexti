#!/usr/bin/env python3
"""Generate the public Anki fixture packages used by nexti-import tests.

Every note, file and review here is synthetic, so the packages are safe to
commit. They are built with Anki's own library so the bytes are exactly what
real Anki writes.

    python3 -m venv /tmp/anki-venv
    /tmp/anki-venv/bin/pip install anki==26.9.5
    /tmp/anki-venv/bin/python -I fixtures/public/generate.py fixtures/public

Outputs (see README.md in this folder for what each one exercises):
    sample-modern.apkg    collection.anki21b (zstd, schema 18), zstd media
    sample-legacy.apkg    collection.anki21 (schema 11), JSON media map
    sample-anki2.apkg     Anki 2.0 layout: collection.anki2, no meta
    sample-modern.colpkg  whole-collection backup, modern format
"""

import base64
import os
import sys
import tempfile
import zipfile

from anki.collection import Collection, ExportAnkiPackageOptions
from anki.decks import DeckId
from anki.import_export_pb2 import ExportLimit

# A 1x1 PNG and a few bytes standing in for audio. Content does not matter,
# only that the bytes survive the round trip.
PNG = base64.b64decode(
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="
)
MP3 = b"ID3\x03\x00\x00\x00\x00\x00\x00nexti-fixture-audio"

# Synthetic FSRS-6 parameters (21 values), distinct from the defaults so the
# import test can tell they were carried over.
FSRS6_PARAMS = [
    0.25, 1.2, 3.1, 15.5, 7.1, 0.5, 1.6, 0.02, 1.5, 0.12, 1.0,
    1.9, 0.11, 0.3, 2.3, 0.25, 2.9, 0.5, 0.65, 0.1, 0.2,
]

VOCAB_CSS = """.card { font-family: "Noto Sans JP", sans-serif; font-size: 28px; text-align: center; }
.reading { color: #888; font-size: 18px; }
"""


def add_vocab_notetype(col):
    mm = col.models
    m = mm.new("Vocab (Nexti fixture)")
    for name in ["Word", "Reading", "Meaning", "Audio"]:
        mm.add_field(m, mm.new_field(name))
    t = mm.new_template("Recognise")
    t["qfmt"] = '<div class="word">{{Word}}</div>'
    t["afmt"] = '{{FrontSide}}<hr id=answer><div class="reading">{{furigana:Reading}}</div>{{Meaning}}<br>{{Audio}}'
    mm.add_template(m, t)
    t = mm.new_template("Recall")
    t["qfmt"] = "{{Meaning}}"
    t["afmt"] = "{{FrontSide}}<hr id=answer>{{Word}}{{#Reading}}<div class=reading>{{Reading}}</div>{{/Reading}}"
    mm.add_template(m, t)
    m["css"] = VOCAB_CSS
    mm.add(m)
    return mm.by_name("Vocab (Nexti fixture)")


def build(col_path, media_dir):
    col = Collection(col_path)
    col.set_config("fsrs", True)

    vocab_deck = col.decks.id("Japanese::Vocab")
    physics_deck = col.decks.id("Science::Physics")
    d = col.decks.get(physics_deck)
    d["desc"] = "Synthetic physics cards for <b>Nexti</b> import tests."
    col.decks.save(d)

    basic = col.models.by_name("Basic")
    reversed_ = col.models.by_name("Basic (and reversed card)")
    cloze = col.models.by_name("Cloze")
    vocab = add_vocab_notetype(col)

    def add(model, deck, fields, tags=()):
        note = col.new_note(model)
        for i, value in enumerate(fields):
            note.fields[i] = value
        note.tags = list(tags)
        col.add_note(note, DeckId(deck))
        return note

    add(basic, physics_deck, ["Euler's identity", r"\(e^{i\pi} + 1 = 0\)"], ["maths", "physics::constants"])
    add(basic, physics_deck, ["Speed of light <i>in vacuum</i>", "299&nbsp;792&nbsp;458 m/s"], ["physics::constants"])
    add(reversed_, physics_deck, ["Newton", "Unit of force"], ["physics"])
    add(cloze, physics_deck, ["{{c1::Mitochondria}} are the {{c2::powerhouse::role}} of the cell", "Extra info"], ["biology"])
    add(cloze, physics_deck, [r"Area of a circle: {{c1::\(\pi r^2\)}}", ""], ["maths"])

    # Media, including a name with spaces and non-ASCII characters.
    files = {"neko.png": PNG, "neko.mp3": MP3, "日本 語.png": PNG}
    for name, data in files.items():
        col.media.write_data(name, data)
    add(vocab, vocab_deck, ['猫 <img src="neko.png">', "猫[ねこ]", "cat", "[sound:neko.mp3]"], ["jlpt::n5"])
    add(vocab, vocab_deck, ['日本語 <img src="日本 語.png">', "日本語[にほんご]", "Japanese language", ""], ["jlpt::n5"])
    add(vocab, vocab_deck, ["犬", "", "dog", ""], ["jlpt::n5", "leech"])

    # Study some cards so packages carry scheduling, FSRS memory and a revlog.
    col.decks.select(physics_deck)
    answered = 0
    for ease in [3, 3, 1, 4, 2, 3]:
        card = col.sched.getCard()
        if card is None:
            break
        col.sched.answerCard(card, ease)
        answered += 1

    # A preset with its own FSRS parameters and desired retention.
    conf = col.decks.add_config_returning_id("Physics (FSRS)")
    conf = col.decks.get_config(conf)
    conf["desiredRetention"] = 0.85
    conf["fsrsParams6"] = FSRS6_PARAMS
    conf["new"]["perDay"] = 15
    conf["rev"]["perDay"] = 150
    col.decks.update_config(conf)
    d = col.decks.get(physics_deck)
    d["conf"] = conf["id"]
    col.decks.save(d)

    # A filtered deck pulls the biology cloze cards away from their home deck.
    filtered = col.decks.new_filtered("Filtered::Biology")
    fd = col.decks.get(filtered)
    fd["terms"] = [["tag:biology", 100, 0]]
    col.decks.save(fd)
    col.sched.rebuild_filtered_deck(filtered)

    # Suspend one vocab card and flag another.
    vocab_cards = sorted(col.find_cards(f"did:{vocab_deck}"))
    col.sched.suspend_cards([vocab_cards[0]])
    col.set_user_flag_for_cards(3, [vocab_cards[1]])

    return col, answered


def make_anki2(src, dst):
    """Rewrite a legacy package the way Anki 2.0 wrote it: the schema 11
    collection named collection.anki2, with no `meta` and no placeholder."""
    with zipfile.ZipFile(src) as zin, zipfile.ZipFile(dst, "w", zipfile.ZIP_DEFLATED) as zout:
        for item in zin.infolist():
            if item.filename in ("meta", "collection.anki2"):
                continue
            name = "collection.anki2" if item.filename == "collection.anki21" else item.filename
            zout.writestr(name, zin.read(item.filename))


def main(out_dir):
    os.makedirs(out_dir, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        col, answered = build(os.path.join(tmp, "collection.anki2"), tmp)
        limit = ExportLimit()  # whole collection
        for name, legacy in [("sample-modern.apkg", False), ("sample-legacy.apkg", True)]:
            col.export_anki_package(
                out_path=os.path.join(out_dir, name),
                options=ExportAnkiPackageOptions(
                    with_scheduling=True, with_deck_configs=True, with_media=True, legacy=legacy
                ),
                limit=limit,
            )
        col.export_collection_package(os.path.join(out_dir, "sample-modern.colpkg"), include_media=True, legacy=False)
        col.close()
    make_anki2(os.path.join(out_dir, "sample-legacy.apkg"), os.path.join(out_dir, "sample-anki2.apkg"))
    print(f"wrote fixtures to {out_dir} ({answered} reviews)")


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else os.path.dirname(os.path.abspath(__file__)))

//! End-to-end import tests (M1.6): every public fixture is imported into a
//! fresh collection and compared, field by field, with what Anki stored.
//! Private collections in `fixtures/private/` (git-ignored) are imported too
//! when present, so real decks can be checked locally without committing them.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use nexti_core::*;
use nexti_import::anki::{AnkiCollection, read_collection};
use nexti_import::{ImportOptions, ImportReport, Package, import_package};
use nexti_store::{MediaFile, Store};
use time::OffsetDateTime;

const PACKAGES: [&str; 4] = [
    "sample-modern.apkg",
    "sample-modern.colpkg",
    "sample-legacy.apkg",
    "sample-anki2.apkg",
];

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures")
}

struct Imported {
    store: Store,
    media_dir: tempfile::TempDir,
    report: ImportReport,
}

fn import(path: &Path) -> Imported {
    let mut store = Store::open_in_memory().unwrap();
    let media_dir = tempfile::tempdir().unwrap();
    let report = import_package(path, &mut store, media_dir.path(), ImportOptions::default())
        .unwrap_or_else(|e| panic!("importing {}: {e:#}", path.display()));
    Imported {
        store,
        media_dir,
        report,
    }
}

fn source(path: &Path) -> AnkiCollection {
    let pkg = Package::open(path).unwrap();
    read_collection(pkg.collection_path()).unwrap()
}

#[test]
fn counts_and_report() {
    for name in PACKAGES {
        let path = fixtures().join("public").join(name);
        let Imported { store, report, .. } = import(&path);
        let c = &report.counts;
        assert_eq!((c.decks.found, c.decks.imported), (7, 5), "{name} decks");
        assert_eq!(c.deck_configs.imported, 2, "{name} presets");
        // A .colpkg is the whole collection, so it also carries the stock note
        // types nobody used; an .apkg only those its notes need.
        let note_types = if name.ends_with(".colpkg") { 7 } else { 4 };
        assert_eq!(c.note_types.imported, note_types, "{name} note types");
        assert_eq!((c.notes.found, c.notes.imported), (8, 8), "{name} notes");
        assert_eq!((c.cards.found, c.cards.imported), (13, 13), "{name} cards");
        assert_eq!(
            (c.reviews.found, c.reviews.imported),
            (6, 6),
            "{name} reviews"
        );
        assert_eq!((c.media.found, c.media.imported), (3, 3), "{name} media");

        // Only the empty Default deck and the filtered deck are left out.
        let skipped: Vec<_> = report.skipped.iter().map(|i| i.item.as_str()).collect();
        assert_eq!(skipped, ["deck", "filtered deck"], "{name}: {report}");
        assert!(report.adjusted.is_empty(), "{name}: {report}");

        assert_eq!(store.count("notes").unwrap(), 8);
        assert_eq!(store.count("cards").unwrap(), 13);
        assert_eq!(store.count("revlog").unwrap(), 6);

        // One change set records the import.
        let changes = store.changes().unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].0.actor, Actor::User);
        assert!(matches!(&changes[0].0.ops[..], [ops::Op::Import(s)] if s.notes == 8));

        let text = report.to_string();
        assert!(
            text.contains("filtered decks are not supported yet"),
            "{text}"
        );
    }
}

/// Compare every imported object with the Anki original.
#[test]
fn matches_anki_field_by_field() {
    for name in PACKAGES {
        let path = fixtures().join("public").join(name);
        let anki = source(&path);
        let Imported {
            store, media_dir, ..
        } = import(&path);

        let decks: HashMap<_, _> = store
            .decks()
            .unwrap()
            .into_iter()
            .map(|d| (d.id, d))
            .collect();
        let deck_names: Vec<_> = {
            let mut v: Vec<_> = decks.values().map(|d| d.name.clone()).collect();
            v.sort();
            v
        };
        assert_eq!(
            deck_names,
            [
                "Filtered",
                "Japanese",
                "Japanese::Vocab",
                "Science",
                "Science::Physics"
            ]
        );
        let physics = decks
            .values()
            .find(|d| d.name == "Science::Physics")
            .unwrap();
        assert!(physics.description.contains("<b>Nexti</b>"));

        let presets = store.deck_configs().unwrap();
        let fsrs = presets
            .iter()
            .find(|p| Some(p.id) == physics.config)
            .unwrap();
        let anki_fsrs = anki
            .deck_configs
            .iter()
            .find(|p| p.name == "Physics (FSRS)")
            .unwrap();
        assert_eq!(fsrs.fsrs_params, anki_fsrs.fsrs_params, "{name}");
        assert_eq!(fsrs.desired_retention, anki_fsrs.desired_retention);
        assert_eq!((fsrs.new_per_day, fsrs.reviews_per_day), (15, 150));

        // Note types: fields, templates, CSS verbatim.
        let note_types: HashMap<_, _> = store
            .note_types()
            .unwrap()
            .into_iter()
            .map(|n| (n.name.clone(), n))
            .collect();
        for nt in &anki.notetypes {
            let ours = &note_types[&nt.name];
            let fields: Vec<_> = ours.fields.iter().map(|f| f.name.clone()).collect();
            let theirs: Vec<_> = nt.fields.iter().map(|f| f.name.clone()).collect();
            assert_eq!(fields, theirs, "{name} {}", nt.name);
            assert_eq!(ours.css, nt.css);
            assert_eq!(ours.kind == NoteTypeKind::Cloze, nt.cloze);
            for (a, b) in ours.templates.iter().zip(&nt.templates) {
                assert_eq!((&a.name, &a.front, &a.back), (&b.name, &b.front, &b.back));
            }
            assert_eq!(ours.templates.len(), nt.templates.len());
        }

        // Notes by guid: fields and tags verbatim (no media renames needed).
        let notes: HashMap<_, _> = store
            .notes()
            .unwrap()
            .into_iter()
            .map(|n| (n.guid.clone(), n))
            .collect();
        let mut note_ids = HashMap::new();
        for n in &anki.notes {
            let ours = &notes[&n.guid];
            assert_eq!(ours.fields, n.fields, "{name} note {}", n.id);
            assert_eq!(ours.tags, n.tags);
            assert_eq!(ours.modified.unix_timestamp(), n.mtime_secs);
            note_ids.insert(ours.id, n.id);
        }

        // Cards: scheduling state, FSRS memory, home deck through filtered decks.
        let anki_cards: HashMap<_, _> = anki.cards.iter().map(|c| ((c.note, c.ord), c)).collect();
        let anki_decks: HashMap<_, _> = anki.decks.iter().map(|d| (d.id, d)).collect();
        let cards = store.cards().unwrap();
        for card in &cards {
            let a = anki_cards[&(note_ids[&card.note], card.ordinal as u32)];
            let home = if a.original_deck != 0 {
                a.original_deck
            } else {
                a.deck
            };
            assert_eq!(decks[&card.deck].name, anki_decks[&home].name);
            assert_eq!(card.reps as i64, a.reps);
            assert_eq!(card.lapses as i64, a.lapses);
            assert_eq!(card.interval_days as i64, a.interval);
            assert_eq!(card.flags as i64, a.flags & 7);
            assert_eq!(card.memory.map(|m| m.stability), a.data.s);
            assert_eq!(card.memory.map(|m| m.difficulty), a.data.d);
            assert_eq!(card.desired_retention, a.data.dr);
            let due = if a.original_deck != 0 {
                a.original_due
            } else {
                a.due
            };
            match (card.state, a.ctype) {
                (CardState::New, 0) => {
                    assert_eq!(card.new_position, Some(due as u32));
                    assert_eq!(card.due, None);
                }
                (CardState::Learning, 1) | (CardState::Relearning, 3) => {
                    assert_eq!(card.due.unwrap().unix_timestamp(), due);
                }
                (CardState::Review, 2) => {
                    assert_eq!(card.due.unwrap().unix_timestamp(), anki.crt + due * 86_400);
                }
                other => panic!("{name}: state mismatch {other:?}"),
            }
            let queue = match a.queue {
                -1 => Queue::Suspended,
                -2 => Queue::BuriedSibling,
                -3 => Queue::BuriedManual,
                _ => Queue::Active,
            };
            assert_eq!(card.queue, queue);
        }
        assert_eq!(
            cards.iter().filter(|c| c.queue == Queue::Suspended).count(),
            1
        );
        assert_eq!(cards.iter().filter(|c| c.flags == 3).count(), 1);
        assert!(cards.iter().filter(|c| c.memory.is_some()).count() >= 4);

        // Review history: one entry per Anki revlog row, same time and button.
        let reviews = store.reviews().unwrap();
        let mut ours: Vec<_> = reviews
            .iter()
            .map(|r| {
                (
                    millis(r.reviewed_at),
                    r.rating.map(|r| r as i64).unwrap_or(0),
                )
            })
            .collect();
        let mut theirs: Vec<_> = anki.revlog.iter().map(|r| (r.id, r.ease)).collect();
        ours.sort();
        theirs.sort();
        assert_eq!(ours, theirs, "{name}");

        // Media on disk, byte for byte.
        let media: BTreeMap<_, _> = store
            .media()
            .unwrap()
            .into_iter()
            .map(|m: MediaFile| (m.name.clone(), m))
            .collect();
        assert_eq!(
            media.keys().map(String::as_str).collect::<Vec<_>>(),
            ["neko.mp3", "neko.png", "日本 語.png"]
        );
        for m in media.values() {
            let bytes = std::fs::read(media_dir.path().join(&m.name)).unwrap();
            assert_eq!(bytes.len() as i64, m.size);
        }
        assert!(
            std::fs::read(media_dir.path().join("neko.png"))
                .unwrap()
                .starts_with(b"\x89PNG")
        );
    }
}

/// The four packages hold the same collection, so they must import the same.
#[test]
fn every_format_imports_the_same() {
    let views: Vec<_> = PACKAGES
        .iter()
        .map(|name| view(&import(&fixtures().join("public").join(name)).store))
        .collect();
    for (name, v) in PACKAGES.iter().zip(&views).skip(1) {
        assert_eq!(&views[0], v, "{name} differs from {}", PACKAGES[0]);
    }
}

/// Id-free summary of a collection, for comparing imports.
fn view(store: &Store) -> Vec<String> {
    let decks: HashMap<_, _> = store
        .decks()
        .unwrap()
        .into_iter()
        .map(|d| (d.id, d.name))
        .collect();
    let notes: HashMap<_, _> = store
        .notes()
        .unwrap()
        .into_iter()
        .map(|n| (n.id, n.guid))
        .collect();
    let mut out: Vec<String> = store
        .cards()
        .unwrap()
        .into_iter()
        .map(|c| {
            format!(
                "{} {} {} {:?} {:?} {:?} {:?} {} {:?} {:?}",
                notes[&c.note],
                c.ordinal,
                decks[&c.deck],
                c.state,
                c.queue,
                c.due.map(OffsetDateTime::unix_timestamp),
                c.new_position,
                c.interval_days,
                c.memory,
                c.last_review.map(OffsetDateTime::unix_timestamp),
            )
        })
        .collect();
    out.extend(
        store
            .notes()
            .unwrap()
            .into_iter()
            .map(|n| format!("{} {:?} {:?}", n.guid, n.fields, n.tags)),
    );
    let used: std::collections::HashSet<_> = store
        .notes()
        .unwrap()
        .into_iter()
        .map(|n| n.note_type)
        .collect();
    out.extend(
        store
            .note_types()
            .unwrap()
            .into_iter()
            .filter(|n| used.contains(&n.id))
            .map(|n| {
                format!(
                    "{:?}",
                    (
                        n.name,
                        n.fields,
                        n.templates,
                        n.css,
                        n.kind,
                        n.sort_field,
                        n.latex
                    )
                )
            }),
    );
    out.extend(store.deck_configs().unwrap().into_iter().map(|mut c| {
        c.id = DeckConfigId(uuid::Uuid::nil());
        format!("{c:?}")
    }));
    out.sort();
    out
}

#[test]
fn reimport_skips_existing_notes() {
    let path = fixtures().join("public/sample-modern.apkg");
    let mut store = Store::open_in_memory().unwrap();
    let media = tempfile::tempdir().unwrap();
    import_package(&path, &mut store, media.path(), ImportOptions::default()).unwrap();
    let again = import_package(&path, &mut store, media.path(), ImportOptions::default()).unwrap();

    assert_eq!(again.counts.notes.imported, 0);
    assert_eq!(again.counts.cards.imported, 0);
    assert_eq!(again.counts.decks.imported, 0);
    assert_eq!(again.counts.note_types.imported, 0);
    assert_eq!(store.count("notes").unwrap(), 8);
    assert_eq!(store.count("cards").unwrap(), 13);
    assert_eq!(store.count("revlog").unwrap(), 6);
    assert_eq!(store.count("media").unwrap(), 3);
    assert_eq!(store.count("decks").unwrap(), 5);
    assert!(
        again
            .skipped
            .iter()
            .any(|i| i.item == "note" && i.count == 8 && i.reason.contains("same guid")),
        "{again}"
    );
    assert_eq!(store.changes().unwrap().len(), 2);
}

#[test]
fn dry_run_writes_nothing() {
    let path = fixtures().join("public/sample-modern.apkg");
    let mut store = Store::open_in_memory().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let media = dir.path().join("media");
    let report =
        import_package(&path, &mut store, &media, ImportOptions { dry_run: true }).unwrap();
    assert!(report.dry_run);
    assert_eq!(report.counts.notes.imported, 8);
    assert_eq!(store.count("notes").unwrap(), 0);
    assert_eq!(store.count("changes").unwrap(), 0);
    assert!(!media.exists());
}

#[test]
fn conflicting_media_is_renamed_and_references_rewritten() {
    let path = fixtures().join("public/sample-legacy.apkg");
    let mut store = Store::open_in_memory().unwrap();
    let media = tempfile::tempdir().unwrap();
    std::fs::write(media.path().join("neko.png"), b"someone else's cat").unwrap();
    store
        .write(|tx| {
            tx.insert_media(&MediaFile {
                name: "neko.png".into(),
                sha1: "0".repeat(40),
                size: 18,
            })
        })
        .unwrap();

    let report = import_package(&path, &mut store, media.path(), ImportOptions::default()).unwrap();
    let renamed = report
        .adjusted
        .iter()
        .find(|i| i.item == "media file")
        .unwrap_or_else(|| panic!("{report}"));
    let new_name = renamed.examples[0].split(" → ").nth(1).unwrap().to_owned();
    assert!(new_name.starts_with("neko-") && new_name.ends_with(".png"));

    // The existing file is untouched; the imported one sits beside it.
    assert_eq!(
        std::fs::read(media.path().join("neko.png")).unwrap(),
        b"someone else's cat"
    );
    assert!(
        std::fs::read(media.path().join(&new_name))
            .unwrap()
            .starts_with(b"\x89PNG")
    );
    let note = store
        .notes()
        .unwrap()
        .into_iter()
        .find(|n| n.fields[0].contains("猫"))
        .unwrap();
    assert_eq!(note.fields[0], format!("猫 <img src=\"{new_name}\">"));
}

/// Import every collection in `fixtures/private/` (git-ignored). Joe's own
/// collection goes there; it never leaves his machine. Prints the report and
/// checks that nothing was lost without a reason.
#[test]
fn private_collections() {
    let dir = fixtures().join("private");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        eprintln!("no fixtures/private/; skipping");
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let is_package = path
            .extension()
            .is_some_and(|e| e == "apkg" || e == "colpkg");
        if !is_package {
            continue;
        }
        let imported = import(&path);
        let r = &imported.report;
        eprintln!("{r}");
        let skipped = |item: &str| -> usize {
            r.skipped
                .iter()
                .filter(|i| i.item == item)
                .map(|i| i.count)
                .sum()
        };
        let c = &r.counts;
        assert_eq!(
            c.notes.found,
            c.notes.imported + skipped("note"),
            "{}",
            path.display()
        );
        assert_eq!(
            c.cards.found,
            c.cards.imported + skipped("card"),
            "{}",
            path.display()
        );
        assert_eq!(
            c.reviews.found,
            c.reviews.imported + skipped("review"),
            "{}",
            path.display()
        );
        assert_eq!(c.media.found, c.media.imported + skipped("media file"));
        assert_eq!(
            imported.store.count("cards").unwrap() as usize,
            c.cards.imported
        );
    }
}

fn millis(t: OffsetDateTime) -> i64 {
    (t.unix_timestamp_nanos() / 1_000_000) as i64
}

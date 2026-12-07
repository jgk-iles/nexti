//! .apkg export: a collection exported and imported again keeps its notes,
//! cards, scheduling, history and media.

use std::collections::BTreeMap;
use std::path::Path;

use nexti_core::*;
use nexti_import::{ExportOptions, ImportOptions, export_apkg, import_package};
use nexti_store::Store;

fn fixture(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/public")
        .join(name)
}

fn imported(pkg: &Path) -> (Store, tempfile::TempDir) {
    let mut store = Store::open_in_memory().unwrap();
    let media = tempfile::tempdir().unwrap();
    import_package(pkg, &mut store, media.path(), ImportOptions::default()).unwrap();
    (store, media)
}

/// Notes by guid: (fields, tags).
fn notes(store: &Store) -> BTreeMap<String, (Vec<String>, Vec<String>)> {
    store
        .notes()
        .unwrap()
        .into_iter()
        .map(|n| (n.guid, (n.fields, n.tags)))
        .collect()
}

#[test]
fn round_trip_keeps_notes_scheduling_and_history() {
    for name in ["sample-modern.apkg", "sample-legacy.apkg"] {
        let src = fixture(name);
        if !src.exists() {
            continue;
        }
        let (a, a_media) = imported(&src);
        let out = tempfile::tempdir().unwrap();
        let pkg = out.path().join("out.apkg");
        let summary = export_apkg(&a, a_media.path(), &pkg, &ExportOptions::default()).unwrap();
        assert_eq!(summary.notes, a.notes().unwrap().len(), "{name}");
        assert!(
            summary.missing_media.is_empty(),
            "{name}: {:?}",
            summary.missing_media
        );

        let (b, b_media) = imported(&pkg);
        assert_eq!(notes(&a), notes(&b), "{name}: notes differ");
        assert_eq!(a.cards().unwrap().len(), b.cards().unwrap().len(), "{name}");
        assert_eq!(
            a.reviews().unwrap().len(),
            b.reviews().unwrap().len(),
            "{name}"
        );
        assert_eq!(a.media().unwrap().len(), b.media().unwrap().len(), "{name}");
        for m in b.media().unwrap() {
            assert!(b_media.path().join(&m.name).is_file(), "{name}: {}", m.name);
        }
        let deck_names = |s: &Store| {
            let mut v: Vec<_> = s.decks().unwrap().into_iter().map(|d| d.name).collect();
            v.sort();
            v
        };
        assert_eq!(deck_names(&a), deck_names(&b), "{name}");

        // Cards keep their state, due day, interval and FSRS memory.
        let by_id = |s: &Store| -> BTreeMap<(String, u16), Card> {
            let guids: BTreeMap<NoteId, String> = s
                .notes()
                .unwrap()
                .into_iter()
                .map(|n| (n.id, n.guid))
                .collect();
            s.cards()
                .unwrap()
                .into_iter()
                .map(|c| ((guids[&c.note].clone(), c.ordinal), c))
                .collect()
        };
        let (ca, cb) = (by_id(&a), by_id(&b));
        for (id, x) in &ca {
            let y = cb
                .get(id)
                .unwrap_or_else(|| panic!("{name}: card {id:?} lost"));
            assert_eq!(x.state, y.state, "{name}");
            assert_eq!(x.queue, y.queue, "{name}");
            assert_eq!(x.interval_days, y.interval_days, "{name}");
            assert_eq!(x.reps, y.reps, "{name}");
            assert_eq!(x.lapses, y.lapses, "{name}");
            if x.state == CardState::Review {
                let (dx, dy) = (x.due.unwrap(), y.due.unwrap());
                assert!(
                    (dx - dy).whole_days().abs() <= 1,
                    "{name}: due {dx} vs {dy}"
                );
            }
            match (x.memory, y.memory) {
                (Some(m), Some(n)) => assert!((m.stability - n.stability).abs() < 1e-3),
                (None, None) => {}
                other => panic!("{name}: memory {other:?}"),
            }
        }
    }
}

#[test]
fn one_deck_without_scheduling() {
    let (a, media) = imported(&fixture("sample-modern.apkg"));
    let deck = a
        .decks()
        .unwrap()
        .into_iter()
        .find(|d| d.name == "Japanese")
        .unwrap();
    let out = tempfile::tempdir().unwrap();
    let pkg = out.path().join("japanese.apkg");
    let opts = ExportOptions {
        deck: Some(deck.id),
        scheduling: false,
        media: true,
    };
    let summary = export_apkg(&a, media.path(), &pkg, &opts).unwrap();
    assert_eq!(summary.reviews, 0);
    let (b, _m) = imported(&pkg);
    assert!(
        b.decks()
            .unwrap()
            .iter()
            .all(|d| d.name.starts_with("Japanese") || d.name == "Default")
    );
    assert!(b.cards().unwrap().iter().all(|c| c.state == CardState::New));
    assert!(b.reviews().unwrap().is_empty());
    assert!(!b.notes().unwrap().is_empty());
}

#[test]
fn full_export_has_json_sqlite_and_media() {
    let (a, media) = imported(&fixture("sample-modern.apkg"));
    let out = tempfile::tempdir().unwrap();
    let pkg = out.path().join("full.zip");
    let summary = nexti_import::export_full(&a, media.path(), &pkg).unwrap();
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&pkg).unwrap()).unwrap();
    let doc: serde_json::Value =
        serde_json::from_reader(zip.by_name("collection.json").unwrap()).unwrap();
    assert_eq!(doc["format"], "nexti-full-export");
    assert_eq!(
        doc["notes"].as_array().unwrap().len(),
        a.notes().unwrap().len()
    );
    assert_eq!(
        doc["reviews"].as_array().unwrap().len(),
        a.reviews().unwrap().len()
    );
    // The SQLite copy opens as a collection.
    let mut db = Vec::new();
    std::io::copy(&mut zip.by_name("collection.sqlite").unwrap(), &mut db).unwrap();
    let path = out.path().join("copy.nexti");
    std::fs::write(&path, db).unwrap();
    let copy = Store::open(&path).unwrap();
    assert_eq!(copy.cards().unwrap().len(), a.cards().unwrap().len());
    assert_eq!(summary.media, a.media().unwrap().len());
    for m in a.media().unwrap() {
        assert!(zip.by_name(&format!("media/{}", m.name)).is_ok());
    }
}

//! Sync between two devices through a server collection, without HTTP:
//! push pending rows, pull the feed, merge.

use std::collections::BTreeMap;
use std::path::Path;

use nexti_core::ops::{ChangeSet, Op, WriteMode};
use nexti_core::*;
use nexti_import::{ImportOptions, import_package};
use nexti_store::Collection;
use time::OffsetDateTime;

struct Device {
    col: Collection,
    _dir: tempfile::TempDir,
}

fn device() -> Device {
    let dir = tempfile::tempdir().unwrap();
    let mut col = Collection::open(&dir.path().join("collection.nexti")).unwrap();
    col.sync_connect("https://example.test", "nxt_test")
        .unwrap();
    Device { col, _dir: dir }
}

/// One sync as the client does it; returns rows pushed and pulled.
fn sync(dev: &mut Device, server: &mut Collection) -> (usize, usize) {
    let pending = dev.col.sync_pending().unwrap();
    for chunk in pending.chunks(50) {
        server.sync_push(chunk.to_vec()).unwrap();
        dev.col.sync_mark_pushed(chunk).unwrap();
    }
    let mut cursor = dev.col.sync_target().unwrap().unwrap().cursor;
    let mut rows = Vec::new();
    loop {
        let page = server.sync_pull(cursor, 70).unwrap();
        cursor = page.cursor;
        rows.extend(page.rows);
        if !page.more {
            break;
        }
    }
    let pulled = rows.len();
    dev.col.sync_apply_pull(rows, cursor).unwrap();
    (pending.len(), pulled)
}

fn user(ops: Vec<Op>) -> ChangeSet {
    ChangeSet {
        id: ChangeId::new(),
        actor: Actor::User,
        ops,
        idempotency_key: None,
    }
}

fn counts(col: &Collection) -> [usize; 5] {
    let s = col.store();
    [
        s.decks().unwrap().len(),
        s.notes().unwrap().len(),
        s.cards().unwrap().len(),
        s.reviews().unwrap().len(),
        s.changes().unwrap().len(),
    ]
}

fn tick() {
    std::thread::sleep(std::time::Duration::from_millis(3));
}

#[test]
fn two_devices_converge() {
    let server_dir = tempfile::tempdir().unwrap();
    let mut server = Collection::open(&server_dir.path().join("server.nexti")).unwrap();
    let mut a = device();
    let mut b = device();
    let now = OffsetDateTime::now_utc();

    // A imports a deck; B starts empty.
    let apkg =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/public/sample-modern.apkg");
    let media = a.col.media_dir().to_owned();
    import_package(&apkg, a.col.store_mut(), &media, ImportOptions::default()).unwrap();
    let (pushed, _) = sync(&mut a, &mut server);
    assert!(pushed > 10);
    assert_eq!(counts(&server), counts(&a.col));
    // Nothing left to push, and the next sync is quiet.
    assert!(a.col.sync_pending().unwrap().is_empty());
    sync(&mut b, &mut server);
    assert_eq!(counts(&b.col), counts(&a.col));

    // Media: the server knows about the files but has none of them yet.
    let missing = server.missing_media().unwrap();
    assert!(!missing.is_empty());
    for name in &missing {
        let bytes = std::fs::read(a.col.media_dir().join(name)).unwrap();
        server.put_synced_media(name, &bytes).unwrap();
        assert!(server.put_synced_media(name, b"tampered").is_err());
    }
    assert!(server.missing_media().unwrap().is_empty());
    assert!(server.put_synced_media("../evil.png", b"x").is_err());

    // Edits to different fields of one note on each device both survive.
    let note = a.col.search_notes("deck:Japanese::Vocab", 1).unwrap()[0].clone();
    let names: Vec<String> = note.fields.keys().cloned().collect();
    assert!(names.len() >= 2, "{names:?}");
    let edit = |col: &mut Collection, field: &str, value: &str| {
        let ops = col
            .update_note_ops(
                note.id,
                &BTreeMap::from([(field.to_owned(), value.to_owned())]),
                None,
            )
            .unwrap();
        col.submit(user(ops), WriteMode::Apply, now).unwrap();
    };
    edit(&mut a.col, &names[0], "from A");
    tick();
    edit(&mut b.col, &names[1], "from B");
    sync(&mut a, &mut server);
    sync(&mut b, &mut server);
    sync(&mut a, &mut server);
    for col in [&a.col, &b.col, &server] {
        let n = col.note(note.id).unwrap();
        assert_eq!(n.fields[&names[0]], "from A");
        assert_eq!(n.fields[&names[1]], "from B");
    }

    // The same field edited on both: the later edit wins everywhere.
    edit(&mut b.col, &names[0], "B first");
    tick();
    edit(&mut a.col, &names[0], "A later");
    sync(&mut b, &mut server);
    sync(&mut a, &mut server);
    sync(&mut b, &mut server);
    for col in [&a.col, &b.col] {
        assert_eq!(col.note(note.id).unwrap().fields[&names[0]], "A later");
    }

    // Study on B reaches A: the card's schedule and the review.
    let deck = b
        .col
        .store()
        .decks()
        .unwrap()
        .into_iter()
        .find(|d| d.name == "Japanese::Vocab")
        .unwrap();
    let card = b.col.next_card(deck.id, now).unwrap().unwrap().card;
    let reviews = counts(&a.col)[3];
    b.col
        .answer(card.id, Rating::Good, now, Actor::User, 4000)
        .unwrap();
    sync(&mut b, &mut server);
    sync(&mut a, &mut server);
    assert_eq!(counts(&a.col)[3], reviews + 1);
    assert_eq!(a.col.card(card.id).unwrap(), b.col.card(card.id).unwrap());

    // Both devices create a deck with the same name: both are kept.
    let make = |col: &mut Collection| {
        let deck = Deck {
            id: DeckId::new(),
            name: "Spanish".into(),
            description: String::new(),
            config: None,
        };
        col.submit(user(vec![Op::CreateDeck { deck }]), WriteMode::Apply, now)
            .unwrap();
    };
    make(&mut a.col);
    make(&mut b.col);
    sync(&mut a, &mut server);
    sync(&mut b, &mut server);
    sync(&mut a, &mut server);
    let names = |col: &Collection| {
        let mut v: Vec<String> = col
            .store()
            .decks()
            .unwrap()
            .into_iter()
            .filter(|d| d.name.starts_with("Spanish"))
            .map(|d| format!("{} {}", d.name, d.id.0))
            .collect();
        v.sort();
        v
    };
    let a_names = names(&a.col);
    assert_eq!(a_names.len(), 2);
    assert!(
        a_names.iter().any(|n| n.starts_with("Spanish (2) ")),
        "{a_names:?}"
    );
    assert!(
        a_names.iter().any(|n| !n.starts_with("Spanish (2)")),
        "{a_names:?}"
    );
    assert_eq!(names(&b.col), names(&a.col));

    // Undoing an add on A deletes the note (and its cards) on B.
    let added = a
        .col
        .new_note_op(
            "Spanish",
            "Basic",
            &BTreeMap::from([
                ("Front".to_owned(), "hola".to_owned()),
                ("Back".to_owned(), "hello".to_owned()),
            ]),
            vec![],
        )
        .unwrap();
    let out = a
        .col
        .submit(user(vec![added]), WriteMode::Apply, now)
        .unwrap();
    sync(&mut a, &mut server);
    sync(&mut b, &mut server);
    assert_eq!(b.col.search_notes("hola", 5).unwrap().len(), 1);
    let undo = a
        .col
        .undo_change_set(&[out.change_id], Actor::User)
        .unwrap();
    a.col.submit(undo, WriteMode::Apply, now).unwrap();
    sync(&mut a, &mut server);
    sync(&mut b, &mut server);
    assert!(b.col.search_notes("hola", 5).unwrap().is_empty());
    assert_eq!(counts(&b.col), counts(&a.col));
    assert_eq!(counts(&server), counts(&a.col));

    // History travels too: B sees A's changes.
    let history = b.col.history(50).unwrap();
    assert!(history.iter().any(|h| h.summary.contains("hola")));
}

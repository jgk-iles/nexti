//! The card browser's rows and bulk tag changes.

use std::path::Path;

use nexti_core::ops::{ChangeSet, WriteMode};
use nexti_core::*;
use nexti_import::{ImportOptions, import_package};
use nexti_store::{Collection, Store};
use time::OffsetDateTime;

fn imported() -> (Collection, tempfile::TempDir) {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/public/sample-modern.apkg");
    let mut store = Store::open_in_memory().unwrap();
    let media = tempfile::tempdir().unwrap();
    import_package(&path, &mut store, media.path(), ImportOptions::default()).unwrap();
    (
        Collection::from_store(store, media.path().to_owned()),
        media,
    )
}

#[test]
fn browse_rows_and_tags() {
    let (mut col, _m) = imported();
    let all = col.browse("", 1000).unwrap();
    assert_eq!(all.total, col.store().cards().unwrap().len());
    assert_eq!(all.rows.len(), all.total);
    let row = &all.rows[0];
    assert!(!row.sort_field.is_empty());
    assert!(
        !row.sort_field.contains('<'),
        "plain text: {}",
        row.sort_field
    );
    assert!(!row.deck.is_empty() && !row.card_name.is_empty());

    let limited = col.browse("", 2).unwrap();
    assert_eq!(limited.rows.len(), 2);
    assert_eq!(limited.total, all.total);

    let vocab = col.browse("deck:Japanese::Vocab", 100).unwrap();
    assert!(vocab.rows.iter().all(|r| r.deck == "Japanese::Vocab"));
    let mut notes: Vec<NoteId> = vocab.rows.iter().map(|r| r.note).collect();
    notes.sort_by_key(|n| n.0);
    notes.dedup();

    let ops = col
        .change_tags_ops(&notes, &["Leech  hard".into()], &[])
        .unwrap();
    assert_eq!(ops.len(), notes.len());
    col.submit(
        ChangeSet {
            id: ChangeId::new(),
            actor: Actor::User,
            ops,
            idempotency_key: None,
        },
        WriteMode::Apply,
        OffsetDateTime::now_utc(),
    )
    .unwrap();
    let tagged = col.browse("tag:hard", 100).unwrap();
    assert_eq!(tagged.total, vocab.total);
    assert!(tagged.rows[0].tags.iter().any(|t| t == "Leech"));
    // Already there: nothing to do. Removing ignores case.
    assert!(
        col.change_tags_ops(&notes, &["hard".into()], &[])
            .unwrap()
            .is_empty()
    );
    let ops = col.change_tags_ops(&notes, &[], &["LEECH".into()]).unwrap();
    assert_eq!(ops.len(), notes.len());
}

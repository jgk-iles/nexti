//! Agent writes over an imported collection: proposals, accept/reject, Auto
//! mode, validation errors an agent can act on, search and previews.

use std::collections::BTreeMap;
use std::path::Path;

use nexti_core::ops::{ChangeSet, Op, WriteMode};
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
    let col = Collection::from_store(store, media.path().to_owned());
    (col, media)
}

fn claude() -> Actor {
    Actor::Agent {
        name: "Claude".into(),
        via: AgentChannel::Mcp,
    }
}

fn fields(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn change(actor: Actor, ops: Vec<Op>) -> ChangeSet {
    ChangeSet {
        id: ChangeId::new(),
        actor,
        ops,
        idempotency_key: None,
    }
}

#[test]
fn agent_adds_are_proposed_then_accepted() {
    let (mut col, _m) = imported();
    let now = OffsetDateTime::now_utc();
    let cards_before = col.store().cards().unwrap().len();
    let op = col
        .new_note_op(
            "Science::Physics",
            "Basic",
            &fields(&[("Front", "Zorblax constant?"), ("Back", "c ≈ 3×10⁸ m/s")]),
            vec!["physics".into()],
        )
        .unwrap();
    let cs = change(claude(), vec![op]);
    let id = cs.id;
    let out = col.submit(cs, WriteMode::Apply, now).unwrap();
    assert_eq!(out.status, "proposed");
    assert!(
        out.summary[0].contains("Zorblax constant?"),
        "{:?}",
        out.summary
    );
    // Nothing written yet.
    assert_eq!(col.store().cards().unwrap().len(), cards_before);
    assert_eq!(col.proposal_count().unwrap(), 1);
    let p = &col.proposals().unwrap()[0];
    assert_eq!(p.change.id, id);

    col.accept(id, now).unwrap();
    assert_eq!(col.proposal_count().unwrap(), 0);
    assert_eq!(col.change_status(id).unwrap().as_deref(), Some("applied"));
    assert_eq!(col.store().cards().unwrap().len(), cards_before + 1);
    let found = col.search_notes("deck:science \"zorblax", 10).unwrap();
    assert!(found.is_empty(), "quote is matched literally");
    let found = col
        .search_notes("deck:science zorblax tag:physics", 10)
        .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].cards, 1);

    // The new card is studyable in its deck.
    let decks = col.deck_list(now).unwrap();
    let physics = decks.iter().find(|d| d.name == "Science::Physics").unwrap();
    assert_eq!(physics.counts.new, 2);
}

#[test]
fn reject_and_auto_mode() {
    let (mut col, _m) = imported();
    let now = OffsetDateTime::now_utc();
    let notes_before = col.store().notes().unwrap().len();
    let op = col
        .new_note_op(
            "Japanese::Vocab",
            "Cloze",
            &fields(&[("Text", "{{c1::Paris}} is in {{c2::France}}")]),
            vec![],
        )
        .unwrap();
    let cs = change(claude(), vec![op.clone()]);
    let id = cs.id;
    col.submit(cs, WriteMode::Apply, now).unwrap();
    col.reject(id).unwrap();
    assert_eq!(col.change_status(id).unwrap().as_deref(), Some("rejected"));
    assert!(col.accept(id, now).is_err());
    assert_eq!(col.store().notes().unwrap().len(), notes_before);

    // Auto mode applies directly; cloze makes one card per number.
    col.set_auto_mode(&claude(), true).unwrap();
    let out = col
        .submit(change(claude(), vec![op]), WriteMode::Apply, now)
        .unwrap();
    assert_eq!(out.status, "applied");
    let found = col.search_notes("paris note:cloze", 10).unwrap();
    assert_eq!(found[0].cards, 2);

    // Dry run never writes, even for the user.
    let op = col
        .new_note_op(
            "Japanese::Vocab",
            "Basic",
            &fields(&[("Front", "x"), ("Back", "y")]),
            vec![],
        )
        .unwrap();
    let out = col
        .submit(change(Actor::User, vec![op]), WriteMode::DryRun, now)
        .unwrap();
    assert_eq!(out.status, "dry_run");
    assert_eq!(col.store().notes().unwrap().len(), notes_before + 1);
}

#[test]
fn helpful_errors() {
    let (col, _m) = imported();
    let err = |r: Result<Op, nexti_store::AgentError>| r.unwrap_err().to_string();
    assert!(err(col.new_note_op("Nope", "Basic", &fields(&[]), vec![])).contains("list_decks"));
    assert!(
        err(col.new_note_op("Japanese::Vocab", "Nope", &fields(&[]), vec![])).contains("Cloze")
    );
    assert!(
        err(col.new_note_op(
            "Japanese::Vocab",
            "Basic",
            &fields(&[("Question", "x")]),
            vec![]
        ))
        .contains("\"Front\"")
    );
    // A note that makes no cards is refused at submit.
    let mut col = col;
    let op = col
        .new_note_op(
            "Japanese::Vocab",
            "Basic",
            &fields(&[("Back", "only a back")]),
            vec![],
        )
        .unwrap();
    let e = col
        .submit(
            change(claude(), vec![op]),
            WriteMode::Apply,
            OffsetDateTime::now_utc(),
        )
        .unwrap_err();
    assert!(e.to_string().contains("no cards"), "{e}");
}

#[test]
fn edits_and_previews() {
    let (mut col, _m) = imported();
    let now = OffsetDateTime::now_utc();
    col.set_auto_mode(&claude(), true).unwrap();
    let op = col
        .new_note_op(
            "Japanese::Vocab",
            "Cloze",
            &fields(&[("Text", "{{c1::H2O}} is water")]),
            vec![],
        )
        .unwrap();
    col.submit(change(claude(), vec![op]), WriteMode::Apply, now)
        .unwrap();
    let note = col.search_notes("h2o", 1).unwrap().remove(0);
    // Adding a second cloze adds a card.
    let edit = Op::UpdateNoteFields {
        note: note.id,
        fields: vec!["{{c1::H2O}} is {{c2::water}}".into(), String::new()],
    };
    col.submit(change(claude(), vec![edit]), WriteMode::Apply, now)
        .unwrap();
    let note = col.note(note.id).unwrap();
    assert_eq!(note.cards, 2);
    assert!(note.fields["Text"].contains("c2::water"));

    let cards = col
        .preview_note("Cloze", &fields(&[("Text", "{{c1::a}} {{c2::b}}")]))
        .unwrap();
    assert_eq!(cards.len(), 2);
    assert!(cards[0].question.contains("[...]"));
}

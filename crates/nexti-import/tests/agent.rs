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
    assert!(
        col.search_notes("deck:science \"zorblax", 10).is_err(),
        "unterminated quote is a syntax error"
    );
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

#[test]
fn notes_into_a_new_deck_propose_the_deck_too() {
    let (mut col, _m) = imported();
    let now = OffsetDateTime::now_utc();
    let decks_before = col.store().decks().unwrap().len();
    let note = |front: &str| (fields(&[("Front", front), ("Back", "b")]), vec![]);
    // A new subdeck under a new parent: both are proposed, in order.
    let ops = col
        .add_notes_ops(" Spanish :: Restaurant ", "Basic", vec![note("la cuenta")])
        .unwrap();
    assert!(matches!(&ops[0], Op::CreateDeck { deck } if deck.name == "Spanish"));
    assert!(matches!(&ops[1], Op::CreateDeck { deck } if deck.name == "Spanish::Restaurant"));
    let first = change(claude(), ops);
    let first_id = first.id;
    let out = col.submit(first, WriteMode::Apply, now).unwrap();
    assert_eq!(out.status, "proposed");
    assert_eq!(out.summary[1], "New deck: Spanish::Restaurant");
    assert!(
        out.summary[2].starts_with("Add to Spanish::Restaurant:"),
        "{:?}",
        out.summary
    );
    assert_eq!(col.store().decks().unwrap().len(), decks_before);
    // The review screen names the deck that doesn't exist yet.
    let pending = col.proposals().unwrap();
    assert!(pending[0].summary[2].starts_with("Add to Spanish::Restaurant:"));

    // A second batch before the first is accepted proposes the deck again;
    // accepting both makes one deck, holding both notes.
    let second = change(
        claude(),
        col.add_notes_ops("spanish::restaurant", "Basic", vec![note("la propina")])
            .unwrap(),
    );
    let second_id = second.id;
    col.submit(second, WriteMode::Apply, now).unwrap();
    col.accept(first_id, now).unwrap();
    col.accept(second_id, now).unwrap();
    let decks = col.store().decks().unwrap();
    assert_eq!(decks.len(), decks_before + 2);
    assert_eq!(
        decks
            .iter()
            .filter(|d| d.name.to_lowercase() == "spanish::restaurant")
            .count(),
        1
    );
    let found = col.search_notes("deck:Spanish::Restaurant", 10).unwrap();
    assert_eq!(found.len(), 2);

    // Existing decks are reused, ignoring case.
    let ops = col
        .add_notes_ops("japanese::vocab", "Basic", vec![note("x")])
        .unwrap();
    assert_eq!(ops.len(), 1);
}

#[test]
fn create_deck_alone() {
    let (mut col, _m) = imported();
    let now = OffsetDateTime::now_utc();
    let err = |r: Result<Vec<Op>, nexti_store::AgentError>| r.unwrap_err().to_string();
    assert!(err(col.create_deck_ops("Japanese::Vocab")).contains("already exists"));
    assert!(err(col.create_deck_ops("Japanese::::X")).contains("not a valid deck name"));
    let ops = col.create_deck_ops("Japanese::Grammar").unwrap();
    assert_eq!(ops.len(), 1);
    let id = change(claude(), ops);
    let cid = id.id;
    col.submit(id, WriteMode::Apply, now).unwrap();
    col.reject(cid).unwrap();
    assert!(
        !col.store()
            .decks()
            .unwrap()
            .iter()
            .any(|d| d.name == "Japanese::Grammar")
    );
    // The user applies directly.
    let ops = col.create_deck_ops("Japanese::Grammar").unwrap();
    col.submit(change(Actor::User, ops), WriteMode::Apply, now)
        .unwrap();
    assert!(
        col.store()
            .decks()
            .unwrap()
            .iter()
            .any(|d| d.name == "Japanese::Grammar")
    );
    let list = col.deck_list(now).unwrap();
    assert!(list.iter().any(|d| d.name == "Japanese::Grammar"));
}

#[test]
fn proposal_items_show_every_card_and_accept_or_reject_in_part() {
    let (mut col, _m) = imported();
    let now = OffsetDateTime::now_utc();
    let note = |front: &str| (fields(&[("Front", front), ("Back", "b")]), vec![]);
    let ops = col
        .add_notes_ops(
            "Spanish::Food",
            "Basic",
            vec![
                note("el pan"),
                note("la leche"),
                note("el queso"),
                note("la sal"),
            ],
        )
        .unwrap();
    // Two new decks, then four notes.
    assert_eq!(ops.len(), 6);
    let cs = change(claude(), ops);
    let id = cs.id;
    col.submit(cs, WriteMode::Apply, now).unwrap();

    let p = col.proposals().unwrap().remove(0);
    assert_eq!(p.items.len(), 6);
    let cards: Vec<_> = p.items.iter().filter(|i| i.kind == "add_note").collect();
    assert_eq!(cards.len(), 4);
    let first = cards[0];
    assert_eq!(first.deck.as_deref(), Some("Spanish::Food"));
    assert_eq!(first.note_type.as_deref(), Some("Basic"));
    assert_eq!(first.fields[0].name, "Front");
    assert_eq!(first.fields[0].value, "el pan");
    assert_eq!(first.fields[0].old, None);
    assert_eq!(first.cards, 1);
    assert!(first.preview.as_ref().unwrap().question.contains("el pan"));
    // Previews stay out of what agents receive.
    let json = serde_json::to_value(&p).unwrap();
    assert!(json["items"][2].get("preview").is_none());

    // Reject one card: it goes, the rest wait.
    let leche = cards[1].index;
    col.reject_items(id, &[leche]).unwrap();
    let p = col.proposals().unwrap().remove(0);
    assert_eq!(p.change.id, id);
    assert_eq!(p.items.len(), 5);
    assert!(!p.summary.iter().any(|s| s.contains("la leche")));

    // Accept one card: its new decks come with it; the others still wait.
    let pan = p
        .items
        .iter()
        .find(|i| i.summary.contains("el pan"))
        .unwrap()
        .index;
    col.accept_items(id, &[pan], now).unwrap();
    assert_eq!(col.search_notes("deck:Spanish::Food", 10).unwrap().len(), 1);
    let p = col.proposals().unwrap().remove(0);
    assert_eq!(p.items.len(), 2);
    assert!(p.items.iter().all(|i| i.kind == "add_note"));

    // Accepting the rest finishes the proposal.
    let rest: Vec<usize> = p.items.iter().map(|i| i.index).collect();
    col.accept_items(id, &rest, now).unwrap();
    assert_eq!(col.proposal_count().unwrap(), 0);
    assert_eq!(col.search_notes("deck:Spanish::Food", 10).unwrap().len(), 3);

    // Rejecting a new deck drops the notes going into it.
    let ops = col
        .add_notes_ops("German::Food", "Basic", vec![note("das Brot")])
        .unwrap();
    let cs = change(claude(), ops);
    let id = cs.id;
    col.submit(cs, WriteMode::Apply, now).unwrap();
    col.reject_items(id, &[1]).unwrap();
    let p = col.proposals().unwrap().remove(0);
    assert_eq!(p.items.len(), 1);
    assert_eq!(p.items[0].kind, "create_deck");
    assert!(col.accept_items(id, &[7], now).is_err());
}

#[test]
fn edit_items_show_old_and_new_values() {
    let (mut col, _m) = imported();
    let now = OffsetDateTime::now_utc();
    let note = col
        .search_notes("deck:Science::Physics", 1)
        .unwrap()
        .remove(0);
    let old_front = note.fields["Front"].clone();
    let edit = Op::UpdateNoteFields {
        note: note.id,
        fields: vec![format!("{old_front}!"), note.fields["Back"].clone()],
    };
    col.submit(change(claude(), vec![edit]), WriteMode::Apply, now)
        .unwrap();
    let item = col.proposals().unwrap().remove(0).items.remove(0);
    assert_eq!(item.kind, "update_note");
    assert_eq!(item.fields[0].old.as_deref(), Some(old_front.as_str()));
    assert_eq!(item.fields[0].value, format!("{old_front}!"));
    assert_eq!(
        item.fields[1].old, None,
        "unchanged fields have no old value"
    );
}

#[test]
fn history_shows_who_and_undo_puts_things_back() {
    let (mut col, _m) = imported();
    let now = OffsetDateTime::now_utc();
    col.set_auto_mode(&claude(), true).unwrap();
    let cards_before = col.store().cards().unwrap().len();
    let add = col
        .new_note_op(
            "Japanese::Vocab",
            "Cloze",
            &fields(&[("Text", "{{c1::Zinc}} is element 30")]),
            vec![],
        )
        .unwrap();
    let added = col
        .submit(change(claude(), vec![add]), WriteMode::Apply, now)
        .unwrap();
    let note = col.search_notes("zinc", 1).unwrap().remove(0);
    let edit = Op::UpdateNoteFields {
        note: note.id,
        fields: vec!["{{c1::Zinc}} is element {{c2::30}}".into(), String::new()],
    };
    let edited = col
        .submit(change(claude(), vec![edit]), WriteMode::Apply, now)
        .unwrap();
    assert_eq!(col.note(note.id).unwrap().cards, 2);

    let history = col.history(10).unwrap();
    assert_eq!(history[0].id, edited.change_id);
    assert_eq!(history[1].id, added.change_id);
    assert_eq!(history[0].actor, "agent Claude (MCP)");
    assert!(history[0].undoable);
    assert!(
        history[1].summary.contains("Zinc"),
        "{}",
        history[1].summary
    );

    // The add can't be undone while the later edit stands.
    let set = col
        .undo_change_set(&[added.change_id], Actor::User)
        .unwrap();
    let err = col.submit(set, WriteMode::Apply, now).unwrap_err();
    assert!(err.to_string().contains("later change"), "{err}");

    // An agent's undo is a proposal.
    col.set_auto_mode(&claude(), false).unwrap();
    let set = col.undo_change_set(&[edited.change_id], claude()).unwrap();
    let out = col.submit(set, WriteMode::Apply, now).unwrap();
    assert_eq!(out.status, "proposed");
    assert!(
        out.summary[0].starts_with("Undo Edit note"),
        "{:?}",
        out.summary
    );
    col.reject(out.change_id).unwrap();

    // Undoing both together, newest first, works for the user.
    let ids = col.last_undoable(2).unwrap();
    assert_eq!(ids, vec![edited.change_id, added.change_id]);
    let set = col.undo_change_set(&ids, Actor::User).unwrap();
    let out = col.submit(set, WriteMode::Apply, now).unwrap();
    assert_eq!(out.status, "applied");
    assert_eq!(col.store().cards().unwrap().len(), cards_before);
    assert!(col.search_notes("zinc", 1).unwrap().is_empty());
    let history = col.history(10).unwrap();
    assert_eq!(history[0].actor, "you");
    assert!(!history[0].undoable, "an undo itself is not undoable");
    assert_eq!(
        col.change_status(added.change_id).unwrap().as_deref(),
        Some("undone")
    );
}

#[test]
fn undo_an_edit_restores_fields_and_cards() {
    let (mut col, _m) = imported();
    let now = OffsetDateTime::now_utc();
    let note = col
        .search_notes("deck:Japanese::Vocab", 1)
        .unwrap()
        .remove(0);
    let card = col
        .store()
        .cards()
        .unwrap()
        .into_iter()
        .find(|c| c.note == note.id)
        .unwrap();
    let mut edited_fields: Vec<String> = Vec::new();
    for (i, _) in note.fields.iter().enumerate() {
        edited_fields.push(format!("changed {i}"));
    }
    let edit = Op::UpdateNoteFields {
        note: note.id,
        fields: edited_fields,
    };
    let suspend = Op::Suspend {
        cards: vec![card.id],
    };
    let out = col
        .submit(
            change(Actor::User, vec![edit, suspend]),
            WriteMode::Apply,
            now,
        )
        .unwrap();
    assert_eq!(out.status, "applied");
    assert_eq!(col.card(card.id).unwrap().queue, Queue::Suspended);

    let set = col.undo_change_set(&[out.change_id], Actor::User).unwrap();
    col.submit(set, WriteMode::Apply, now).unwrap();
    let back = col.note(note.id).unwrap();
    assert_eq!(back.fields, note.fields);
    assert_eq!(col.card(card.id).unwrap().queue, card.queue);
}

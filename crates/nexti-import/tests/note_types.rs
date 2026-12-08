//! Editing note types over an imported collection: renaming, adding,
//! removing and reordering fields and templates, previews, proposals and
//! undo.

use std::collections::BTreeMap;
use std::path::Path;

use nexti_core::ops::{ChangeSet, Op, WriteMode};
use nexti_core::*;
use nexti_import::{ImportOptions, import_package};
use nexti_store::{Collection, FieldEdit, NoteTypeEdit, Store, TemplateEdit};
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

fn change(actor: Actor, ops: Vec<Op>) -> ChangeSet {
    ChangeSet {
        id: ChangeId::new(),
        actor,
        ops,
        idempotency_key: None,
    }
}

fn field(name: &str, from: Option<&str>) -> FieldEdit {
    FieldEdit {
        name: name.into(),
        from: from.map(Into::into),
        ..Default::default()
    }
}

fn basic_notes(col: &Collection) -> Vec<nexti_store::NoteView> {
    col.search_notes("note:Basic", 1000).unwrap()
}

fn apply(col: &mut Collection, actor: Actor, op: Op) -> nexti_store::Submitted {
    col.submit(
        change(actor, vec![op]),
        WriteMode::Apply,
        OffsetDateTime::now_utc(),
    )
    .unwrap()
}

fn undo(col: &mut Collection, id: ChangeId) -> Result<(), String> {
    let set = col
        .undo_change_set(&[id], Actor::User)
        .map_err(|e| e.to_string())?;
    col.submit(set, WriteMode::Apply, OffsetDateTime::now_utc())
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[test]
fn rename_add_and_reorder_fields_then_undo() {
    let (mut col, _m) = imported();
    let before = basic_notes(&col);
    assert!(!before.is_empty());
    let edit = NoteTypeEdit {
        fields: Some(vec![
            field("Meaning", Some("Back")),
            field("Front", None),
            field("Extra", None),
        ]),
        ..Default::default()
    };
    // The preview shows a real note under the new fields.
    let preview = col.preview_note_type_edit("Basic", &edit, None).unwrap();
    assert!(!preview.is_empty());

    let op = col.update_note_type_op("Basic", &edit).unwrap();
    let out = apply(&mut col, Actor::User, op);
    assert_eq!(out.status, "applied");
    assert!(
        out.summary[0].contains("add 1 field") && out.summary[0].contains("rename 1 field"),
        "{:?}",
        out.summary
    );
    let nt = col.note_type("Basic").unwrap();
    let names: Vec<&str> = nt.fields.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["Meaning", "Front", "Extra"]);
    for old in &before {
        let now = col.note(old.id).unwrap();
        assert_eq!(now.fields["Meaning"], old.fields["Back"]);
        assert_eq!(now.fields["Front"], old.fields["Front"]);
        assert_eq!(now.fields["Extra"], "");
    }
    // Templates follow the rename.
    assert!(
        nt.templates[0].back.contains("{{Meaning}}"),
        "{}",
        nt.templates[0].back
    );
    assert!(!nt.templates[0].back.contains("{{Back}}"));

    undo(&mut col, out.change_id).unwrap();
    let nt = col.note_type("Basic").unwrap();
    let names: Vec<&str> = nt.fields.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["Front", "Back"]);
    for old in &before {
        assert_eq!(col.note(old.id).unwrap().fields, old.fields);
    }
    assert!(nt.templates[0].back.contains("{{Back}}"));
}

#[test]
fn adding_a_template_makes_cards_and_undo_removes_them() {
    let (mut col, _m) = imported();
    let notes = basic_notes(&col);
    let cards_before = col.store().cards().unwrap().len();
    let edit = NoteTypeEdit {
        templates: Some(vec![
            TemplateEdit {
                name: "Card 1".into(),
                ..Default::default()
            },
            TemplateEdit {
                name: "Reverse".into(),
                front: Some("{{Back}}".into()),
                back: Some("{{FrontSide}}<hr id=answer>{{Front}}".into()),
                ..Default::default()
            },
        ]),
        ..Default::default()
    };
    let preview = col.preview_note_type_edit("Basic", &edit, None).unwrap();
    assert_eq!(preview.len(), 2, "both card types render");
    let op = col.update_note_type_op("Basic", &edit).unwrap();
    let out = apply(&mut col, Actor::User, op);
    assert_eq!(out.status, "applied");
    // History describes it against the note type as it was.
    let entry = col.history_entry(out.change_id).unwrap().unwrap();
    assert!(
        entry.summary.contains("add 1 card type") && !entry.summary.contains("remove"),
        "{}",
        entry.summary
    );
    let filled = notes
        .iter()
        .filter(|n| !n.fields["Back"].is_empty())
        .count();
    assert_eq!(col.store().cards().unwrap().len(), cards_before + filled);
    let usage = col
        .note_type_usage(col.note_type("Basic").unwrap().id)
        .unwrap();
    assert_eq!(usage.cards.get(1).copied().unwrap_or(0), filled);

    // Removing a template that has cards is refused.
    let drop = NoteTypeEdit {
        templates: Some(vec![TemplateEdit {
            name: "Card 1".into(),
            ..Default::default()
        }]),
        ..Default::default()
    };
    let op = col.update_note_type_op("Basic", &drop).unwrap();
    let err = col
        .submit(
            change(Actor::User, vec![op]),
            WriteMode::Apply,
            OffsetDateTime::now_utc(),
        )
        .unwrap_err()
        .to_string();
    assert!(err.contains("has") && err.contains("cards"), "{err}");

    undo(&mut col, out.change_id).unwrap();
    assert_eq!(col.store().cards().unwrap().len(), cards_before);
    assert_eq!(col.note_type("Basic").unwrap().templates.len(), 1);
}

#[test]
fn swapping_templates_renumbers_cards() {
    let (mut col, _m) = imported();
    // Give Basic a second template, then swap the two.
    let two = NoteTypeEdit {
        templates: Some(vec![
            TemplateEdit {
                name: "Card 1".into(),
                ..Default::default()
            },
            TemplateEdit {
                name: "Reverse".into(),
                front: Some("{{Back}}".into()),
                back: Some("{{Front}}".into()),
                ..Default::default()
            },
        ]),
        ..Default::default()
    };
    let op = col.update_note_type_op("Basic", &two).unwrap();
    apply(&mut col, Actor::User, op);
    let id = col.note_type("Basic").unwrap().id;
    let before = col.note_type_usage(id).unwrap().cards;
    let swap = NoteTypeEdit {
        templates: Some(vec![
            TemplateEdit {
                name: "Reverse".into(),
                ..Default::default()
            },
            TemplateEdit {
                name: "Card 1".into(),
                ..Default::default()
            },
        ]),
        ..Default::default()
    };
    let op = col.update_note_type_op("Basic", &swap).unwrap();
    let out = apply(&mut col, Actor::User, op);
    let after = col.note_type_usage(id).unwrap().cards;
    assert_eq!(after[0], before[1]);
    assert_eq!(after[1], before[0]);
    undo(&mut col, out.change_id).unwrap();
    assert_eq!(col.note_type_usage(id).unwrap().cards, before);
}

#[test]
fn agents_propose_and_bad_edits_explain_themselves() {
    let (mut col, _m) = imported();
    let agent = Actor::Agent {
        name: "Claude".into(),
        via: AgentChannel::Mcp,
    };
    let edit = NoteTypeEdit {
        css: Some(".card { font-size: 30px; }".into()),
        ..Default::default()
    };
    let op = col.update_note_type_op("Basic", &edit).unwrap();
    let out = apply(&mut col, agent, op);
    assert_eq!(out.status, "proposed");
    assert!(out.summary[0].contains("edit styling"), "{:?}", out.summary);
    assert_ne!(
        col.note_type("Basic").unwrap().css,
        ".card { font-size: 30px; }"
    );
    let p = col.proposals().unwrap();
    assert_eq!(p[0].items[0].kind, "update_note_type");
    col.accept(out.change_id, OffsetDateTime::now_utc())
        .unwrap();
    assert_eq!(
        col.note_type("Basic").unwrap().css,
        ".card { font-size: 30px; }"
    );

    let err = |e: NoteTypeEdit| {
        col.update_note_type_op("Basic", &e)
            .unwrap_err()
            .to_string()
    };
    assert!(err(NoteTypeEdit::default()).contains("nothing to change"));
    assert!(
        err(NoteTypeEdit {
            fields: Some(vec![field("A", None), field("a", None)]),
            ..Default::default()
        })
        .contains("two fields")
    );
    assert!(
        err(NoteTypeEdit {
            fields: Some(vec![field("Front", Some("Nope"))]),
            ..Default::default()
        })
        .contains("no field \"Nope\"")
    );
    assert!(
        err(NoteTypeEdit {
            fields: Some(vec![field("Bad:name", None)]),
            ..Default::default()
        })
        .contains("not a valid field name")
    );
    assert!(
        err(NoteTypeEdit {
            fields: Some(vec![]),
            ..Default::default()
        })
        .contains("at least one field")
    );
}

#[test]
fn undo_is_refused_once_new_notes_use_the_new_fields() {
    let (mut col, _m) = imported();
    let edit = NoteTypeEdit {
        fields: Some(vec![
            field("Front", None),
            field("Back", None),
            field("Notes", None),
        ]),
        ..Default::default()
    };
    let op = col.update_note_type_op("Basic", &edit).unwrap();
    let out = apply(&mut col, Actor::User, op);
    let deck = col.store().decks().unwrap()[0].name.clone();
    let mut fields = BTreeMap::new();
    fields.insert("Front".to_string(), "Fresh question".to_string());
    fields.insert("Notes".to_string(), "a note".to_string());
    let add = col.new_note_op(&deck, "Basic", &fields, vec![]).unwrap();
    apply(&mut col, Actor::User, add);
    let err = undo(&mut col, out.change_id).unwrap_err();
    assert!(err.contains("added since"), "{err}");
}

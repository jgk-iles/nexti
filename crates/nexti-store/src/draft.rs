//! The editor's draft note and agents' suggestions for it (see
//! `nexti_core::draft`). Both live in the collection file, so the desktop
//! app and an MCP server in another process (the pairing agent's) share
//! them; writes there bump `PRAGMA data_version`, which the app polls.
//!
//! The draft is scratch state, so it is kept in `settings`, outside the
//! change log. Adding it to the collection is an ordinary ChangeSet.

use std::collections::BTreeMap;

use nexti_core::draft::{Draft, DraftSuggestion, SuggestionPart, clean_tags, resolve};
use nexti_core::ops::{ChangeSet, Op, OpError, WriteMode, effective_mode};
use nexti_core::render::{RenderedCard, strip_html};
use nexti_core::*;
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use time::OffsetDateTime;

use crate::{AgentError, AgentResult, Collection, Result, Submitted};

const DRAFT_KEY: &str = "editor:draft";
const SUGGESTIONS_KEY: &str = "editor:suggestions";

fn invalid(msg: impl Into<String>) -> AgentError {
    AgentError::Op(OpError::Invalid(msg.into()))
}

/// What happened to an agent's suggestion.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Suggested {
    /// "suggested" (waiting for the user) or "applied" (Auto mode).
    pub status: &'static str,
    pub draft: Draft,
}

/// A field of the draft's note type, as an editor lays it out.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DraftField {
    pub name: String,
    pub value: String,
    pub sticky: bool,
    pub description: String,
}

/// Everything an editor or agent needs to show the draft.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DraftView {
    pub draft: Draft,
    /// The note type's fields in order, with their values.
    pub fields: Vec<DraftField>,
    pub cloze: bool,
    pub suggestions: Vec<DraftSuggestion>,
    /// How many cards adding it would make (0: not ready to add).
    pub cards: usize,
    /// Notes whose first field matches this one's.
    pub duplicates: Vec<NoteId>,
}

impl Collection {
    fn setting<T: serde::de::DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let v: Option<String> = self
            .store
            .conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
                r.get(0)
            })
            .optional()?;
        Ok(match v {
            Some(v) => Some(serde_json::from_str(&v)?),
            None => None,
        })
    }

    fn set_setting(&self, key: &str, value: &impl Serialize) -> Result<()> {
        self.store.conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
            params![key, serde_json::to_string(value)?],
        )?;
        Ok(())
    }

    /// The note being written in the editor, if any.
    pub fn draft(&self) -> Result<Option<Draft>> {
        self.setting(DRAFT_KEY)
    }

    /// Pending agent suggestions for the draft, oldest first.
    pub fn draft_suggestions(&self) -> Result<Vec<DraftSuggestion>> {
        Ok(self.setting(SUGGESTIONS_KEY)?.unwrap_or_default())
    }

    /// Start a draft, or return the one in progress. A new one uses the
    /// given note type and deck, else the first of each in the collection.
    pub fn open_draft(
        &mut self,
        note_type: Option<&str>,
        deck: Option<&str>,
    ) -> AgentResult<Draft> {
        if let Some(d) = self.draft()? {
            return Ok(d);
        }
        let types = self.store.note_types()?;
        let decks = self.store.decks()?;
        let nt = match note_type {
            Some(n) => types.iter().find(|t| t.name == n),
            None => types.first(),
        }
        .ok_or_else(|| invalid("there are no note types yet; import a deck first"))?;
        let deck = match deck {
            Some(n) => decks.iter().find(|d| d.name == n),
            None => decks.first(),
        }
        .ok_or_else(|| invalid("there are no decks yet; import a deck first"))?;
        let draft = Draft {
            note_type: nt.name.clone(),
            deck: deck.name.clone(),
            fields: nt
                .fields
                .iter()
                .map(|f| (f.name.clone(), String::new()))
                .collect(),
            ..Draft::default()
        };
        self.save_draft(draft)
    }

    /// Save the user's draft (they always write directly). Switching note
    /// type keeps the values of fields with the same name, then fills the
    /// rest in order, like Anki's "change note type".
    pub fn save_draft(&mut self, mut draft: Draft) -> AgentResult<Draft> {
        let nt = self.note_type_by_name(&draft.note_type)?;
        if !self.store.decks()?.iter().any(|d| d.name == draft.deck) {
            return Err(invalid(format!("no deck named {:?}", draft.deck)));
        }
        let previous = self.draft()?;
        // Values whose field this note type lacks, in the order the previous
        // note type had them (fields are stored by name, so unordered).
        let old_order: Vec<String> = match &previous {
            Some(p) if p.note_type != draft.note_type => self
                .note_type_by_name(&p.note_type)
                .map(|t| t.fields.into_iter().map(|f| f.name).collect())
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        let rank = |k: &str| old_order.iter().position(|n| n == k).unwrap_or(usize::MAX);
        let mut orphans: Vec<(&String, &String)> = draft
            .fields
            .iter()
            .filter(|(k, v)| !nt.fields.iter().any(|f| &f.name == *k) && !v.is_empty())
            .collect();
        orphans.sort_by_key(|(k, _)| rank(k));
        let mut leftovers: Vec<String> = orphans.into_iter().map(|(_, v)| v.clone()).collect();
        leftovers.reverse();
        let mut fields = BTreeMap::new();
        for f in &nt.fields {
            let v = match draft.fields.remove(&f.name) {
                Some(v) => v,
                None => leftovers.pop().unwrap_or_default(),
            };
            fields.insert(f.name.clone(), v);
        }
        draft.fields = fields;
        draft.tags = clean_tags(&draft.tags);
        draft.revision = previous.map_or(0, |p| p.revision) + 1;
        self.set_setting(DRAFT_KEY, &draft)?;
        // Suggestions for fields this note type doesn't have can't apply.
        let suggestions: Vec<_> = self
            .draft_suggestions()?
            .into_iter()
            .filter_map(|mut s| {
                s.fields.retain(|k, _| draft.fields.contains_key(k));
                (!s.is_empty()).then_some(s)
            })
            .collect();
        self.set_setting(SUGGESTIONS_KEY, &suggestions)?;
        Ok(draft)
    }

    /// Throw the draft and its suggestions away.
    pub fn discard_draft(&mut self) -> Result<()> {
        self.store.conn.execute(
            "DELETE FROM settings WHERE key IN (?1, ?2)",
            params![DRAFT_KEY, SUGGESTIONS_KEY],
        )?;
        Ok(())
    }

    /// An agent proposes field values and/or tags for the draft. It waits
    /// for the user unless Auto mode is on for that agent. A new suggestion
    /// from the same agent is merged into its pending one.
    pub fn suggest_draft(
        &mut self,
        actor: Actor,
        fields: BTreeMap<String, String>,
        tags: Option<Vec<String>>,
        comment: String,
    ) -> AgentResult<Suggested> {
        let mut draft = self
            .draft()?
            .ok_or_else(|| invalid("the user has no note open in the editor"))?;
        if let Some(k) = fields.keys().find(|k| !draft.fields.contains_key(*k)) {
            let names: Vec<&String> = draft.fields.keys().collect();
            return Err(invalid(format!(
                "the note in the editor has no field {k:?}; its fields are {names:?}"
            )));
        }
        let tags = tags.map(clean_tags);
        // Drop values that would change nothing.
        let fields: BTreeMap<String, String> = fields
            .into_iter()
            .filter(|(k, v)| draft.fields.get(k) != Some(v))
            .collect();
        let tags = tags.filter(|t| *t != draft.tags);
        if fields.is_empty() && tags.is_none() {
            return Err(invalid("that suggestion matches the note as it is"));
        }
        let auto = self.auto_mode(&actor)?;
        if effective_mode(&actor, WriteMode::Apply, auto) == WriteMode::Apply {
            draft.fields.extend(fields);
            if let Some(t) = tags {
                draft.tags = t;
            }
            let draft = self.save_draft(draft)?;
            return Ok(Suggested {
                status: "applied",
                draft,
            });
        }
        let mut all = self.draft_suggestions()?;
        match all.iter_mut().find(|s| s.actor == actor) {
            Some(s) => {
                s.fields.extend(fields);
                if tags.is_some() {
                    s.tags = tags;
                }
                if !comment.is_empty() {
                    s.comment = comment;
                }
            }
            None => all.push(DraftSuggestion {
                id: uuid::Uuid::now_v7(),
                actor,
                fields,
                tags,
                comment,
            }),
        }
        self.set_setting(SUGGESTIONS_KEY, &all)?;
        Ok(Suggested {
            status: "suggested",
            draft,
        })
    }

    /// The user accepts or dismisses (part of) a suggestion.
    pub fn resolve_suggestion(
        &mut self,
        id: uuid::Uuid,
        part: &SuggestionPart,
        accept: bool,
    ) -> AgentResult<Draft> {
        let mut draft = self
            .draft()?
            .ok_or_else(|| invalid("no note is open in the editor"))?;
        let mut all = self.draft_suggestions()?;
        let at = all
            .iter()
            .position(|s| s.id == id)
            .ok_or_else(|| invalid("no such suggestion"))?;
        let s = all.remove(at);
        if let Some(rest) = resolve(&mut draft, s, part, accept) {
            all.insert(at, rest);
        }
        self.set_setting(SUGGESTIONS_KEY, &all)?;
        if accept {
            draft = self.save_draft(draft)?;
        }
        Ok(draft)
    }

    /// The draft with its note type's layout, suggestions, card count and
    /// likely duplicates.
    pub fn draft_view(&self) -> AgentResult<Option<DraftView>> {
        let Some(draft) = self.draft()? else {
            return Ok(None);
        };
        let nt = self.note_type_by_name(&draft.note_type)?;
        let fields: Vec<DraftField> = nt
            .fields
            .iter()
            .map(|f| DraftField {
                name: f.name.clone(),
                value: draft.fields.get(&f.name).cloned().unwrap_or_default(),
                sticky: f.sticky,
                description: f.description.clone(),
            })
            .collect();
        let values: Vec<String> = fields.iter().map(|f| f.value.clone()).collect();
        let cards = nexti_core::render::card_ordinals(&nt, &values).len();
        let duplicates = self.duplicates_of(&nt, &values, draft.editing)?;
        Ok(Some(DraftView {
            cloze: nt.kind == NoteTypeKind::Cloze,
            suggestions: self.draft_suggestions()?,
            draft,
            fields,
            cards,
            duplicates,
        }))
    }

    /// Render the cards the draft would make. With `with_suggestions`, shows
    /// pending suggestions as if accepted.
    pub fn preview_draft(&self, with_suggestions: bool) -> AgentResult<Vec<RenderedCard>> {
        let mut draft = self
            .draft()?
            .ok_or_else(|| invalid("no note is open in the editor"))?;
        if with_suggestions {
            for s in self.draft_suggestions()? {
                draft.fields.extend(s.fields);
            }
        }
        self.preview_note(&draft.note_type, &draft.fields)
    }

    /// Add the draft to the collection as the user (or save the note it is
    /// editing), then start the next one: same note type and deck, sticky
    /// fields kept, the rest cleared.
    pub fn add_draft(&mut self, now: OffsetDateTime) -> AgentResult<(Submitted, Draft)> {
        let draft = self
            .draft()?
            .ok_or_else(|| invalid("no note is open in the editor"))?;
        let ops = match draft.editing {
            None => vec![self.new_note_op(
                &draft.deck,
                &draft.note_type,
                &draft.fields,
                draft.tags.clone(),
            )?],
            Some(id) => {
                let nt = self.note_type_by_name(&draft.note_type)?;
                let fields = nt
                    .fields
                    .iter()
                    .map(|f| draft.fields.get(&f.name).cloned().unwrap_or_default())
                    .collect();
                vec![
                    Op::UpdateNoteFields { note: id, fields },
                    Op::SetTags {
                        note: id,
                        tags: draft.tags.clone(),
                    },
                ]
            }
        };
        let submitted = self.submit(
            ChangeSet {
                id: ChangeId::new(),
                actor: Actor::User,
                ops,
                idempotency_key: None,
            },
            WriteMode::Apply,
            now,
        )?;
        let nt = self.note_type_by_name(&draft.note_type)?;
        let next = Draft {
            fields: nt
                .fields
                .iter()
                .map(|f| {
                    let keep = f.sticky && draft.editing.is_none();
                    let v = if keep {
                        draft.fields.get(&f.name).cloned().unwrap_or_default()
                    } else {
                        String::new()
                    };
                    (f.name.clone(), v)
                })
                .collect(),
            editing: None,
            ..draft
        };
        self.set_setting(SUGGESTIONS_KEY, &Vec::<DraftSuggestion>::new())?;
        let next = self.save_draft(next)?;
        Ok((submitted, next))
    }

    /// Notes of the same type whose first field has the same text.
    fn duplicates_of(
        &self,
        nt: &NoteType,
        values: &[String],
        editing: Option<NoteId>,
    ) -> Result<Vec<NoteId>> {
        let key = |s: &str| strip_html(s).trim().to_lowercase();
        let Some(first) = values.first().map(|v| key(v)).filter(|v| !v.is_empty()) else {
            return Ok(Vec::new());
        };
        Ok(self
            .store
            .notes()?
            .into_iter()
            .filter(|n| n.note_type == nt.id && Some(n.id) != editing)
            .filter(|n| n.fields.first().is_some_and(|f| key(f) == first))
            .map(|n| n.id)
            .take(5)
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;

    fn collection() -> Collection {
        let mut store = Store::open_in_memory().unwrap();
        let tx = store.begin().unwrap();
        for name in ["Physics", "Japanese"] {
            tx.insert_deck(&Deck {
                id: DeckId::new(),
                name: name.into(),
                description: String::new(),
                config: None,
            })
            .unwrap();
        }
        let mut extra = FieldDef::named("Extra");
        extra.sticky = true;
        tx.insert_note_type(&NoteType {
            id: NoteTypeId::new(),
            name: "Basic".into(),
            kind: NoteTypeKind::Standard,
            fields: vec![FieldDef::named("Front"), FieldDef::named("Back"), extra],
            templates: vec![CardTemplate {
                name: "Card 1".into(),
                front: "{{Front}}".into(),
                back: "{{FrontSide}}<hr id=answer>{{Back}}".into(),
                browser_front: String::new(),
                browser_back: String::new(),
                target_deck: None,
            }],
            css: String::new(),
            sort_field: 0,
            latex: LatexConfig::default(),
        })
        .unwrap();
        tx.commit().unwrap();
        Collection::from_store(store, std::env::temp_dir().join("nexti-draft-test.media"))
    }

    fn agent() -> Actor {
        Actor::Agent {
            name: "Claude".into(),
            via: AgentChannel::Acp,
        }
    }

    fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn agent_edits_wait_for_the_user_then_apply() {
        let mut col = collection();
        let mut d = col.open_draft(None, Some("Physics")).unwrap();
        d.fields = map(&[("Front", "Escape velocity?"), ("Back", "11 km/s")]);
        col.save_draft(d).unwrap();

        let out = col
            .suggest_draft(agent(), map(&[("Back", "11.2 km/s")]), None, "exact".into())
            .unwrap();
        assert_eq!(out.status, "suggested");
        assert_eq!(col.draft().unwrap().unwrap().fields["Back"], "11 km/s");

        let s = col.draft_suggestions().unwrap().remove(0);
        let d = col
            .resolve_suggestion(s.id, &SuggestionPart::all(), true)
            .unwrap();
        assert_eq!(d.fields["Back"], "11.2 km/s");
        assert!(col.draft_suggestions().unwrap().is_empty());
    }

    #[test]
    fn auto_mode_writes_straight_into_the_draft() {
        let mut col = collection();
        col.open_draft(None, None).unwrap();
        col.set_auto_mode(&agent(), true).unwrap();
        let out = col
            .suggest_draft(
                agent(),
                map(&[("Front", "Hi")]),
                Some(vec!["a".into()]),
                String::new(),
            )
            .unwrap();
        assert_eq!(out.status, "applied");
        assert_eq!(out.draft.fields["Front"], "Hi");
        assert_eq!(out.draft.tags, ["a"]);
    }

    #[test]
    fn suggestions_need_a_draft_and_real_fields() {
        let mut col = collection();
        assert!(
            col.suggest_draft(agent(), map(&[("Front", "x")]), None, String::new())
                .is_err()
        );
        col.open_draft(None, None).unwrap();
        let e = col
            .suggest_draft(agent(), map(&[("Nope", "x")]), None, String::new())
            .unwrap_err();
        assert!(e.to_string().contains("no field \"Nope\""), "{e}");
    }

    #[test]
    fn adding_saves_a_note_as_the_user_and_keeps_sticky_fields() {
        let mut col = collection();
        let mut d = col.open_draft(None, Some("Japanese")).unwrap();
        d.fields = map(&[("Front", "猫"), ("Back", "cat"), ("Extra", "JLPT N5")]);
        d.tags = vec!["n5".into()];
        col.save_draft(d).unwrap();
        assert_eq!(col.draft_view().unwrap().unwrap().cards, 1);

        let (out, next) = col.add_draft(OffsetDateTime::now_utc()).unwrap();
        assert_eq!(out.status, "applied");
        assert_eq!(next.deck, "Japanese");
        assert_eq!(next.fields["Front"], "");
        assert_eq!(next.fields["Extra"], "JLPT N5");
        assert_eq!(next.tags, ["n5"]);
        let notes = col.store().notes().unwrap();
        assert_eq!(notes.len(), 1);
        let changes = col.store().changes().unwrap();
        assert_eq!(changes.last().unwrap().0.actor, Actor::User);

        // The same front again is flagged as a duplicate.
        let mut d = col.draft().unwrap().unwrap();
        d.fields.insert("Front".into(), "<b>猫</b>".into());
        col.save_draft(d).unwrap();
        assert_eq!(col.draft_view().unwrap().unwrap().duplicates, [notes[0].id]);
    }

    #[test]
    fn switching_to_cloze_carries_fields_over_in_order() {
        let mut col = collection();
        let tx = col.store_mut().begin().unwrap();
        tx.insert_note_type(&NoteType {
            id: NoteTypeId::new(),
            name: "Cloze".into(),
            kind: NoteTypeKind::Cloze,
            fields: vec![FieldDef::named("Text"), FieldDef::named("Back Extra")],
            templates: vec![CardTemplate {
                name: "Cloze".into(),
                front: "{{cloze:Text}}".into(),
                back: "{{cloze:Text}}<br>{{Back Extra}}".into(),
                browser_front: String::new(),
                browser_back: String::new(),
                target_deck: None,
            }],
            css: String::new(),
            sort_field: 0,
            latex: LatexConfig::default(),
        })
        .unwrap();
        tx.commit().unwrap();
        let mut d = col.open_draft(Some("Basic"), None).unwrap();
        d.fields = map(&[("Front", "{{c1::Paris}} is in France"), ("Back", "capital")]);
        let mut d = col.save_draft(d).unwrap();
        d.note_type = "Cloze".into();
        let d = col.save_draft(d).unwrap();
        assert_eq!(d.fields["Text"], "{{c1::Paris}} is in France");
        assert_eq!(d.fields["Back Extra"], "capital");
        assert!(col.draft_view().unwrap().unwrap().cloze);
    }

    #[test]
    fn switching_note_type_keeps_matching_fields() {
        let mut col = collection();
        let mut d = col.open_draft(None, None).unwrap();
        d.fields = map(&[("Front", "a"), ("Back", "b")]);
        let d = col.save_draft(d).unwrap();
        assert_eq!(d.revision, 2);
        let mut renamed = d.clone();
        renamed.fields = map(&[("Text", "a"), ("Back", "b")]);
        let d = col.save_draft(renamed).unwrap();
        // "Text" isn't a Basic field: its value moves to the free "Front".
        assert_eq!(d.fields["Front"], "a");
        assert_eq!(d.fields["Back"], "b");
    }
}

//! A collection on disk plus the study operations every surface uses: the
//! desktop app, the CLI, and (later) REST and MCP. Rules live in
//! `nexti_core::study` and `nexti_core::render`; this type loads what they
//! need, persists what they return, and records each write as a ChangeSet.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use nexti_core::ops::{ChangeSet, Op};
use nexti_core::render::{CardContext, RenderedCard, render_card};
use nexti_core::study::{self, DayClock, DueCounts, StudiedToday};
use nexti_core::*;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::{
    ChangeStatus, Result, Store, StoreError, Tx, card_from_row, from_ms, media_dir_for, parse_uuid,
    to_ms,
};

pub(crate) const CARD_COLUMNS: &str =
    "id, note, deck, ordinal, state, queue, due_ms, new_position, interval_days,
    ease_factor, reps, lapses, remaining_steps, stability, difficulty, stability_fast,
    desired_retention, last_review_ms, flags";

pub struct Collection {
    pub(crate) store: Store,
    media_dir: PathBuf,
    clock: DayClock,
}

/// One row of the deck list.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DeckSummary {
    pub id: DeckId,
    pub name: String,
    /// Nesting depth: "A::B" is 1.
    pub depth: usize,
    /// Due today in this deck and its subdecks, within daily limits.
    pub counts: DueCountsView,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct DueCountsView {
    pub new: u32,
    pub learning: u32,
    pub review: u32,
}

impl From<DueCounts> for DueCountsView {
    fn from(c: DueCounts) -> Self {
        Self {
            new: c.new,
            learning: c.learning,
            review: c.review,
        }
    }
}

/// The card to show next, ready to display.
#[derive(Debug, Clone, PartialEq)]
pub struct StudyCard {
    pub card: Card,
    pub rendered: RenderedCard,
    /// What is left in the session, including this card.
    pub counts: DueCountsView,
    /// Interval each button would give, formatted ("10m", "4d").
    pub intervals: [(Rating, String); 4],
    /// Play the card's audio when each side appears (deck option).
    pub autoplay_audio: bool,
    /// Replaying the answer also replays the question's audio (deck option).
    pub replay_question_audio: bool,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct AnswerUndo {
    cards: Vec<Card>,
    review: ReviewId,
}

impl AnswerUndo {
    /// Put the cards back as they were and drop the review.
    pub(crate) fn restore(&self, tx: &Tx<'_>) -> Result<()> {
        for c in &self.cards {
            tx.update_card(c)?;
        }
        tx.tx.execute(
            "DELETE FROM revlog WHERE id = ?1",
            [self.review.0.to_string()],
        )?;
        Ok(())
    }
}

impl Collection {
    /// How typed answers are marked (`nexti_core::typing`). Defaults to
    /// forgiving with lenient accents.
    pub fn typing_options(&self) -> Result<typing::TypingOptions> {
        let v: Option<String> = self
            .store
            .conn
            .query_row("SELECT value FROM settings WHERE key = 'typing'", [], |r| {
                r.get(0)
            })
            .optional()?;
        Ok(v.and_then(|v| serde_json::from_str(&v).ok())
            .unwrap_or_default())
    }

    pub fn set_typing_options(&mut self, opts: typing::TypingOptions) -> Result<()> {
        self.store.conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('typing', ?1)",
            params![serde_json::to_string(&opts)?],
        )?;
        Ok(())
    }

    /// Open (or create) a collection file; media lives beside it.
    pub fn open(path: &Path) -> Result<Self> {
        Ok(Self {
            store: Store::open(path)?,
            media_dir: media_dir_for(path),
            clock: DayClock::default(),
        })
    }

    pub fn from_store(store: Store, media_dir: PathBuf) -> Self {
        Self {
            store,
            media_dir,
            clock: DayClock::default(),
        }
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn store_mut(&mut self) -> &mut Store {
        &mut self.store
    }

    pub fn media_dir(&self) -> &Path {
        &self.media_dir
    }

    pub fn clock(&self) -> DayClock {
        self.clock
    }

    pub fn set_clock(&mut self, clock: DayClock) {
        self.clock = clock;
    }

    /// Every deck with today's due counts (subdecks included), sorted by name.
    pub fn deck_list(&mut self, now: OffsetDateTime) -> Result<Vec<DeckSummary>> {
        self.unbury_if_new_day(now)?;
        let decks = self.store.decks()?;
        let mut out = Vec::with_capacity(decks.len());
        for d in &decks {
            let tree = subtree(&decks, &d.name);
            let cards = self.cards_in(&tree)?;
            let config = self.config_for(d)?;
            let studied = self.studied_today(&tree, now)?;
            out.push(DeckSummary {
                id: d.id,
                name: d.name.clone(),
                depth: d.name.matches("::").count(),
                counts: study::due_counts(&cards, &config, studied, &self.clock, now).into(),
            });
        }
        Ok(out)
    }

    /// The next card to study in a deck (and its subdecks), or `None` when
    /// today's work is done.
    pub fn next_card(&mut self, deck: DeckId, now: OffsetDateTime) -> Result<Option<StudyCard>> {
        self.unbury_if_new_day(now)?;
        let decks = self.store.decks()?;
        let top = decks
            .iter()
            .find(|d| d.id == deck)
            .ok_or(StoreError::Corrupt("no such deck"))?;
        let tree = subtree(&decks, &top.name);
        let cards = self.cards_in(&tree)?;
        let config = self.config_for(top)?;
        let studied = self.studied_today(&tree, now)?;
        let counts = study::due_counts(&cards, &config, studied, &self.clock, now);
        let Some(card) = study::next_card(&cards, &config, studied, &self.clock, now) else {
            return Ok(None);
        };
        let card_config = self.config_for_deck_id(&decks, card.deck)?;
        let intervals = study::preview(card, &card_config, &self.clock, now)
            .map(|(r, d)| (r, study::format_interval(d)));
        let rendered = self.render(card.id)?;
        Ok(Some(StudyCard {
            card: card.clone(),
            rendered,
            counts: counts.into(),
            intervals,
            autoplay_audio: card_config.autoplay_audio,
            replay_question_audio: card_config.replay_question_audio,
        }))
    }

    /// Render a card's question and answer.
    pub fn render(&self, card_id: CardId) -> Result<RenderedCard> {
        let card = self.card(card_id)?;
        let conn = &self.store.conn;
        let (note_type_id, fields, tags): (String, String, String) = conn.query_row(
            "SELECT note_type, fields, tags FROM notes WHERE id = ?1",
            [card.note.0.to_string()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let note_type_id = NoteTypeId(parse_uuid(&note_type_id)?);
        let note_type = self
            .store
            .note_types()?
            .into_iter()
            .find(|n| n.id == note_type_id)
            .ok_or(StoreError::Corrupt("note type missing"))?;
        let fields: Vec<String> = serde_json::from_str(&fields)?;
        let tags: Vec<String> = serde_json::from_str(&tags)?;
        let deck: String = conn.query_row(
            "SELECT name FROM decks WHERE id = ?1",
            [card.deck.0.to_string()],
            |r| r.get(0),
        )?;
        Ok(render_card(&CardContext {
            note_type: &note_type,
            fields: &fields,
            tags: &tags,
            deck: &deck,
            ordinal: card.ordinal,
            flag: card.flags,
        }))
    }

    pub fn card(&self, id: CardId) -> Result<Card> {
        let mut stmt = self
            .store
            .conn
            .prepare_cached(&format!("SELECT {CARD_COLUMNS} FROM cards WHERE id = ?1"))?;
        let mut rows = stmt.query([id.0.to_string()])?;
        match rows.next()? {
            Some(r) => card_from_row(r),
            None => Err(StoreError::Corrupt("no such card")),
        }
    }

    /// Answer a card: reschedule with FSRS, append to the review log, bury
    /// siblings if the preset says so, and record an undoable change.
    pub fn answer(
        &mut self,
        card_id: CardId,
        rating: Rating,
        now: OffsetDateTime,
        actor: Actor,
        taken_ms: u32,
    ) -> Result<study::Answer> {
        let card = self.card(card_id)?;
        let decks = self.store.decks()?;
        let config = self.config_for_deck_id(&decks, card.deck)?;
        let result = study::answer(
            &card,
            rating,
            &config,
            &self.clock,
            now,
            actor.clone(),
            taken_ms,
        );

        let mut before = vec![card.clone()];
        let siblings = self.siblings(&card)?;
        let today = self.clock.day(now);
        let mut buried = Vec::new();
        for s in siblings {
            if s.queue != Queue::Active {
                continue;
            }
            let bury = match s.state {
                CardState::New => config.bury_new_siblings,
                CardState::Review => {
                    config.bury_review_siblings && s.due.is_some_and(|d| self.clock.day(d) <= today)
                }
                CardState::Learning | CardState::Relearning => {
                    config.bury_interday_learning_siblings
                        && s.due.is_some_and(|d| {
                            self.clock.day(d) <= today && self.clock.day(d) != today
                        })
                }
            };
            if bury {
                before.push(s.clone());
                let mut b = s;
                b.queue = Queue::BuriedSibling;
                buried.push(b);
            }
        }

        let change = ChangeSet {
            id: ChangeId::new(),
            actor,
            ops: vec![Op::Answer {
                card: card_id,
                rating,
                review: result.review.id,
            }],
            idempotency_key: None,
        };
        let undo = serde_json::to_value(AnswerUndo {
            cards: before,
            review: result.review.id,
        })?;
        let tx = self.store.begin()?;
        tx.update_card(&result.card)?;
        for b in &buried {
            tx.update_card(b)?;
        }
        tx.insert_review(&result.review)?;
        tx.record_change_with_undo(&change, ChangeStatus::Applied, Some(&undo))?;
        tx.commit()?;
        Ok(result)
    }

    /// Undo the most recent answer that has not been undone. Returns the card
    /// to show again.
    pub fn undo_last_answer(&mut self) -> Result<Option<CardId>> {
        let row: Option<(String, String, String)> = self
            .store
            .conn
            .query_row(
                "SELECT id, ops, undo FROM changes
                 WHERE status = 'applied' AND undo IS NOT NULL AND ops LIKE '%\"op\":\"answer\"%'
                 ORDER BY created_at_ms DESC, id DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((id, _ops, undo)) = row else {
            return Ok(None);
        };
        let undo: AnswerUndo = serde_json::from_str(&undo)?;
        let tx = self.store.begin()?;
        undo.restore(&tx)?;
        tx.set_change_status(ChangeId(parse_uuid(&id)?), ChangeStatus::Undone)?;
        tx.commit()?;
        Ok(undo.cards.first().map(|c| c.id))
    }

    fn siblings(&self, card: &Card) -> Result<Vec<Card>> {
        let mut stmt = self.store.conn.prepare_cached(&format!(
            "SELECT {CARD_COLUMNS} FROM cards WHERE note = ?1 AND id != ?2"
        ))?;
        let mut rows = stmt.query(params![card.note.0.to_string(), card.id.0.to_string()])?;
        let mut out = Vec::new();
        while let Some(r) = rows.next()? {
            out.push(card_from_row(r)?);
        }
        Ok(out)
    }

    pub(crate) fn cards_in(&self, decks: &[DeckId]) -> Result<Vec<Card>> {
        let mut out = Vec::new();
        let mut stmt = self
            .store
            .conn
            .prepare_cached(&format!("SELECT {CARD_COLUMNS} FROM cards WHERE deck = ?1"))?;
        for d in decks {
            let mut rows = stmt.query([d.0.to_string()])?;
            while let Some(r) = rows.next()? {
                out.push(card_from_row(r)?);
            }
        }
        Ok(out)
    }

    pub(crate) fn configs(&self) -> Result<HashMap<DeckConfigId, DeckConfig>> {
        Ok(self
            .store
            .deck_configs()?
            .into_iter()
            .map(|c| (c.id, c))
            .collect())
    }

    /// A deck's preset. Decks without one use the default preset, which is
    /// stored under the nil id once it has been changed (e.g. optimised).
    pub(crate) fn config_for(&self, deck: &Deck) -> Result<DeckConfig> {
        let id = deck.config.unwrap_or(DeckConfigId(uuid::Uuid::nil()));
        Ok(self
            .configs()?
            .remove(&id)
            .unwrap_or_else(study::default_config))
    }

    pub(crate) fn config_for_deck_id(&self, decks: &[Deck], id: DeckId) -> Result<DeckConfig> {
        match decks.iter().find(|d| d.id == id) {
            Some(d) => self.config_for(d),
            None => Ok(study::default_config()),
        }
    }

    fn studied_today(&self, decks: &[DeckId], now: OffsetDateTime) -> Result<StudiedToday> {
        let start = to_ms(self.clock.day_start(self.clock.day(now)));
        let mut studied = StudiedToday::default();
        let mut new_stmt = self.store.conn.prepare_cached(
            "SELECT COUNT(DISTINCT r.card) FROM revlog r JOIN cards c ON c.id = r.card
             WHERE c.deck = ?1 AND r.reviewed_at_ms >= ?2 AND r.kind = 'learn'
               AND NOT EXISTS (SELECT 1 FROM revlog p WHERE p.card = r.card AND p.reviewed_at_ms < ?2)",
        )?;
        let mut rev_stmt = self.store.conn.prepare_cached(
            "SELECT COUNT(DISTINCT r.card) FROM revlog r JOIN cards c ON c.id = r.card
             WHERE c.deck = ?1 AND r.reviewed_at_ms >= ?2 AND r.kind = 'review'",
        )?;
        for d in decks {
            let id = d.0.to_string();
            studied.new += new_stmt.query_row(params![id, start], |r| r.get::<_, u32>(0))?;
            studied.review += rev_stmt.query_row(params![id, start], |r| r.get::<_, u32>(0))?;
        }
        Ok(studied)
    }

    /// Buried cards come back at the start of each study day.
    fn unbury_if_new_day(&mut self, now: OffsetDateTime) -> Result<()> {
        let today = self.clock.day(now).to_string();
        let last: Option<String> = self
            .store
            .conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'unburied_day'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        if last.as_deref() == Some(today.as_str()) {
            return Ok(());
        }
        let tx = self.store.begin()?;
        tx.tx.execute(
            "UPDATE cards SET queue = 'active' WHERE queue IN ('buried_sibling', 'buried_manual')",
            [],
        )?;
        tx.tx.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('unburied_day', ?1)",
            [today],
        )?;
        tx.commit()
    }

    /// When the collection last changed (for clients that poll).
    pub fn last_change_ms(&self) -> Result<Option<OffsetDateTime>> {
        let ms: Option<i64> =
            self.store
                .conn
                .query_row("SELECT MAX(created_at_ms) FROM changes", [], |r| r.get(0))?;
        ms.map(from_ms).transpose()
    }
}

/// Ids of a deck and all its subdecks.
pub(crate) fn subtree(decks: &[Deck], name: &str) -> Vec<DeckId> {
    let prefix = format!("{name}::");
    decks
        .iter()
        .filter(|d| d.name == name || d.name.starts_with(&prefix))
        .map(|d| d.id)
        .collect()
}

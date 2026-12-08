//! Optimise FSRS presets (M2.5), explain due dates and summarise retention
//! and workload (M2.6).

use std::collections::HashMap;

use nexti_core::ops::{ChangeSet, Op, WriteMode};
use nexti_core::optimizer::{self, Answer, Optimized};
use nexti_core::*;
use serde::Serialize;
use time::OffsetDateTime;

use crate::{AgentError, AgentResult, Collection, Result};

/// The result of optimising a preset, saved or not.
#[derive(Debug, Clone, Serialize)]
pub struct OptimizeOutcome {
    pub preset: String,
    pub params: Vec<f32>,
    pub log_loss_before: f32,
    pub log_loss_after: f32,
    pub rmse_before: f32,
    pub rmse_after: f32,
    /// Training items (reviews with history before them).
    pub items: usize,
    pub saved: bool,
}

/// A quick picture of how study is going.
#[derive(Debug, Clone, Serialize)]
pub struct Stats {
    /// Reviews due on each of the next 30 days (index 0 = today, including
    /// overdue).
    pub forecast: Vec<u32>,
    /// Share of review-stage answers in the last 30 days that were not
    /// "Again" (Anki's "true retention").
    pub retention_30d: Option<f32>,
    pub reviews_30d: u32,
    pub reviews_today: u32,
    pub minutes_today: f32,
    pub cards_new: u32,
    pub cards_learning: u32,
    pub cards_review: u32,
    pub cards_suspended: u32,
    /// The retention targets in use, by preset name.
    pub targets: Vec<(String, f32)>,
}

impl Collection {
    fn answers_by_card(&self) -> Result<HashMap<CardId, Vec<Answer>>> {
        let mut out: HashMap<CardId, Vec<Answer>> = HashMap::new();
        for r in self.store.reviews()? {
            if let Some(rating) = r.rating
                && r.kind != ReviewKind::Manual
            {
                out.entry(r.card).or_default().push(Answer {
                    at: r.reviewed_at,
                    rating,
                });
            }
        }
        for v in out.values_mut() {
            v.sort_by_key(|a| a.at);
        }
        Ok(out)
    }

    /// Train FSRS on the history of every card whose deck uses `preset`
    /// (`None` = the default preset) and, if `save`, store the parameters.
    pub fn optimize_preset(
        &mut self,
        preset: Option<DeckConfigId>,
        save: bool,
        actor: Actor,
    ) -> AgentResult<OptimizeOutcome> {
        let decks = self.store.decks()?;
        let mut config = match preset {
            Some(id) => self
                .configs()?
                .remove(&id)
                .ok_or_else(|| AgentError::Op(ops::OpError::NotFound("preset".into())))?,
            None => self.config_for(&Deck {
                id: DeckId::new(),
                name: String::new(),
                description: String::new(),
                config: None,
            })?,
        };
        let deck_ids: Vec<DeckId> = decks
            .iter()
            .filter(|d| d.config.unwrap_or(DeckConfigId(uuid::Uuid::nil())) == config.id)
            .map(|d| d.id)
            .collect();
        let answers = self.answers_by_card()?;
        let histories: Vec<Vec<Answer>> = self
            .store
            .cards()?
            .into_iter()
            .filter(|c| deck_ids.contains(&c.deck))
            .filter_map(|c| answers.get(&c.id).cloned())
            .collect();
        let items = optimizer::training_items(&histories, &self.clock());
        let Optimized {
            params,
            log_loss_before,
            log_loss_after,
            rmse_before,
            rmse_after,
            items,
        } = optimizer::optimize(items, &config.fsrs_params)
            .map_err(|e| AgentError::Op(ops::OpError::Invalid(e.to_string())))?;
        let mut saved = false;
        if save {
            config.fsrs_params = params.clone();
            self.submit(
                ChangeSet {
                    id: ChangeId::new(),
                    actor,
                    ops: vec![Op::SetDeckConfig {
                        config: config.clone(),
                    }],
                    idempotency_key: None,
                },
                WriteMode::Apply,
                OffsetDateTime::now_utc(),
            )
            .map(|s| saved = s.status == "applied")?;
        }
        Ok(OptimizeOutcome {
            preset: config.name,
            params,
            log_loss_before,
            log_loss_after,
            rmse_before,
            rmse_after,
            items,
            saved,
        })
    }

    /// Set a preset's desired retention.
    pub fn set_desired_retention(
        &mut self,
        preset: Option<DeckConfigId>,
        retention: f32,
        actor: Actor,
    ) -> AgentResult<crate::Submitted> {
        let mut config = match preset {
            Some(id) => self
                .configs()?
                .remove(&id)
                .ok_or_else(|| AgentError::Op(ops::OpError::NotFound("preset".into())))?,
            None => self.config_for(&Deck {
                id: DeckId::new(),
                name: String::new(),
                description: String::new(),
                config: None,
            })?,
        };
        config.desired_retention = retention;
        self.submit(
            ChangeSet {
                id: ChangeId::new(),
                actor,
                ops: vec![Op::SetDeckConfig { config }],
                idempotency_key: None,
            },
            WriteMode::Apply,
            OffsetDateTime::now_utc(),
        )
    }

    /// Plain-language reason for a card's due date.
    pub fn why_due(&self, card: CardId, now: OffsetDateTime) -> AgentResult<String> {
        let card = self.card(card)?;
        let decks = self.store.decks()?;
        let config = self.config_for_deck_id(&decks, card.deck)?;
        Ok(optimizer::why_due(&card, &config, now, &self.clock()))
    }

    pub fn stats(&self, now: OffsetDateTime) -> Result<Stats> {
        let clock = self.clock();
        let today = clock.day(now);
        let mut forecast = vec![0u32; 30];
        let (mut new, mut learning, mut review, mut suspended) = (0, 0, 0, 0);
        for c in self.store.cards()? {
            if c.queue == Queue::Suspended {
                suspended += 1;
                continue;
            }
            match c.state {
                CardState::New => new += 1,
                CardState::Learning | CardState::Relearning => learning += 1,
                CardState::Review => review += 1,
            }
            if c.state != CardState::New
                && let Some(due) = c.due
            {
                let d = (clock.day(due) - today).max(0);
                if d < 30 {
                    forecast[d as usize] += 1;
                }
            }
        }
        let (mut passed, mut total, mut reviews_30d, mut reviews_today, mut ms_today) =
            (0u32, 0u32, 0u32, 0u32, 0u64);
        for r in self.store.reviews()? {
            let Some(rating) = r.rating else { continue };
            let ago = today - clock.day(r.reviewed_at);
            if ago < 30 {
                reviews_30d += 1;
                if r.kind == ReviewKind::Review {
                    total += 1;
                    if rating != Rating::Again {
                        passed += 1;
                    }
                }
            }
            if ago == 0 {
                reviews_today += 1;
                ms_today += r.taken_ms as u64;
            }
        }
        let mut targets: Vec<(String, f32)> = Vec::new();
        for d in self.store.decks()? {
            let c = self.config_for(&d)?;
            if !targets.iter().any(|(n, _)| *n == c.name) {
                targets.push((c.name, c.desired_retention));
            }
        }
        Ok(Stats {
            forecast,
            retention_30d: (total > 0).then(|| passed as f32 / total as f32),
            reviews_30d,
            reviews_today,
            minutes_today: ms_today as f32 / 60_000.0,
            cards_new: new,
            cards_learning: learning,
            cards_review: review,
            cards_suspended: suspended,
            targets,
        })
    }
}

impl Collection {
    /// What the study session in `deck` (with subdecks) that began at `since`
    /// achieved: answers, memories that grew, tomorrow's load and this
    /// week's study days. Read-only.
    pub fn session_summary(
        &self,
        deck: DeckId,
        since: OffsetDateTime,
        now: OffsetDateTime,
    ) -> Result<nexti_core::summary::SessionSummary> {
        let decks = self.store.decks()?;
        let top = decks
            .iter()
            .find(|d| d.id == deck)
            .ok_or(crate::StoreError::Corrupt("no such deck"))?;
        let tree = crate::collection::subtree(&decks, &top.name);
        let cards = self.cards_in(&tree)?;
        let reviews = self.store.reviews()?;
        let note_of: HashMap<CardId, NoteId> = cards.iter().map(|c| (c.id, c.note)).collect();
        let note_types: HashMap<NoteTypeId, NoteType> = self
            .store
            .note_types()?
            .into_iter()
            .map(|n| (n.id, n))
            .collect();
        let notes: HashMap<NoteId, Note> =
            self.store.notes()?.into_iter().map(|n| (n.id, n)).collect();
        let label = |id: CardId| -> String {
            let Some(note) = note_of.get(&id).and_then(|n| notes.get(n)) else {
                return String::new();
            };
            let sort = note_types
                .get(&note.note_type)
                .map(|nt| nt.sort_field as usize)
                .unwrap_or(0);
            note.fields
                .get(sort)
                .or(note.fields.first())
                .map(|f| nexti_core::render::strip_html(f).trim().to_owned())
                .unwrap_or_default()
        };
        Ok(nexti_core::summary::session_summary(
            &reviews,
            &cards,
            label,
            &self.clock(),
            since,
            now,
        ))
    }
}

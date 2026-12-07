//! Evaluate Anki-style searches (`nexti_core::search`) against a collection.
//! Queries run in memory over cards joined with their notes, decks and
//! answers, which stays fast into the hundreds of thousands of cards.

use std::collections::HashMap;

use nexti_core::render::strip_html;
use nexti_core::search::{CardFacts, Is, Node, Prop, parse};
use nexti_core::*;
use time::OffsetDateTime;

use crate::{Collection, Result};

/// FSRS-6 default decay, used for retrievability when a preset has no
/// trained parameters.
const DEFAULT_DECAY: f64 = 0.1542;

pub(crate) fn retrievability(days_elapsed: f64, stability: f64, decay: f64) -> f64 {
    if stability <= 0.0 {
        return 0.0;
    }
    let factor = 0.9f64.powf(-1.0 / decay) - 1.0;
    (1.0 + factor * days_elapsed.max(0.0) / stability).powf(-decay)
}

fn days_ago(day_now: i64, day: i64) -> u32 {
    (day_now - day).max(0) as u32
}

impl Collection {
    /// Cards matching an Anki-style search, in collection order.
    pub fn search_cards(&self, query: &str, now: OffsetDateTime) -> Result<Vec<Card>> {
        let node = parse(query)?;
        self.eval(&node, now)
    }

    pub(crate) fn eval(&self, node: &Node, now: OffsetDateTime) -> Result<Vec<Card>> {
        let clock = self.clock();
        let today = clock.day(now);
        let end_of_today = clock.day_start(today + 1);
        let note_types: HashMap<NoteTypeId, NoteType> = self
            .store
            .note_types()?
            .into_iter()
            .map(|n| (n.id, n))
            .collect();
        let decks: HashMap<DeckId, Deck> =
            self.store.decks()?.into_iter().map(|d| (d.id, d)).collect();
        let configs: HashMap<DeckConfigId, DeckConfig> = self
            .store
            .deck_configs()?
            .into_iter()
            .map(|c| (c.id, c))
            .collect();
        struct NoteInfo {
            fields: Vec<String>,
            tags: Vec<String>,
            note_type: NoteTypeId,
            edited_day: i64,
        }
        let notes: HashMap<NoteId, NoteInfo> = self
            .store
            .notes()?
            .into_iter()
            .map(|n| {
                (
                    n.id,
                    NoteInfo {
                        fields: n.fields.iter().map(|f| strip_html(f)).collect(),
                        tags: n.tags,
                        note_type: n.note_type,
                        edited_day: clock.day(n.modified),
                    },
                )
            })
            .collect();
        let mut answers: HashMap<CardId, Vec<(u32, u8)>> = HashMap::new();
        if needs_reviews(node) {
            for r in self.store.reviews()? {
                if let Some(rating) = r.rating {
                    answers
                        .entry(r.card)
                        .or_default()
                        .push((days_ago(today, clock.day(r.reviewed_at)), rating as u8));
                }
            }
        }
        let field_names: HashMap<NoteTypeId, Vec<String>> = note_types
            .iter()
            .map(|(id, nt)| (*id, nt.fields.iter().map(|f| f.name.clone()).collect()))
            .collect();
        let empty: Vec<String> = Vec::new();
        let mut out = Vec::new();
        for card in self.store.cards()? {
            let Some(note) = notes.get(&card.note) else {
                continue;
            };
            let nt = note_types.get(&note.note_type);
            let deck = decks.get(&card.deck);
            let template = match nt {
                Some(nt) if nt.kind == NoteTypeKind::Standard => nt
                    .templates
                    .get(card.ordinal as usize)
                    .map(|t| t.name.clone())
                    .unwrap_or_default(),
                _ => format!("Cloze {}", card.ordinal + 1),
            };
            let decay = deck
                .and_then(|d| d.config)
                .and_then(|c| configs.get(&c))
                .and_then(|c| c.fsrs_params.get(20).copied())
                .map(f64::from)
                .unwrap_or(DEFAULT_DECAY);
            let is = |k: Is| match k {
                Is::New => card.state == CardState::New,
                Is::Learn => matches!(card.state, CardState::Learning | CardState::Relearning),
                Is::Review => matches!(card.state, CardState::Review | CardState::Relearning),
                Is::Due => {
                    card.queue == Queue::Active
                        && card.state != CardState::New
                        && card.due.is_some_and(|d| d < end_of_today)
                }
                Is::Suspended => card.queue == Queue::Suspended,
                Is::Buried => matches!(card.queue, Queue::BuriedSibling | Queue::BuriedManual),
                Is::Leech | Is::Marked => false,
            };
            let prop = |p: Prop| -> Option<f64> {
                Some(match p {
                    Prop::Interval => card.interval_days as f64,
                    Prop::Due => (clock.day(card.due?) - today) as f64,
                    Prop::Reps => card.reps as f64,
                    Prop::Lapses => card.lapses as f64,
                    Prop::Stability => card.memory?.stability as f64,
                    Prop::Difficulty => {
                        // Anki shows difficulty 0..1 in search (stored 1..10).
                        (card.memory?.difficulty as f64 - 1.0) / 9.0
                    }
                    Prop::Retrievability => {
                        let m = card.memory?;
                        let elapsed = (now - card.last_review?).as_seconds_f64() / 86_400.0;
                        retrievability(elapsed, m.stability as f64, decay)
                    }
                })
            };
            let added_day = card
                .id
                .0
                .get_timestamp()
                .map(|ts| {
                    let (secs, _) = ts.to_unix();
                    clock.day(
                        OffsetDateTime::from_unix_timestamp(secs as i64)
                            .unwrap_or(OffsetDateTime::UNIX_EPOCH),
                    )
                })
                .unwrap_or(today);
            let note_id = card.note.0.to_string();
            let card_id = card.id.0.to_string();
            let facts = CardFacts {
                field_names: field_names.get(&note.note_type).unwrap_or(&empty),
                fields: &note.fields,
                tags: &note.tags,
                deck: deck.map(|d| d.name.as_str()).unwrap_or(""),
                note_type: nt.map(|n| n.name.as_str()).unwrap_or(""),
                template: &template,
                ordinal: card.ordinal,
                is: &is,
                flag: card.flags & 0b111,
                prop: &prop,
                answers: answers.get(&card.id).map(Vec::as_slice).unwrap_or(&[]),
                added_days_ago: days_ago(today, added_day),
                edited_days_ago: days_ago(today, note.edited_day),
                note_id: &note_id,
                card_id: &card_id,
            };
            if node.matches(&facts) {
                out.push(card);
            }
        }
        Ok(out)
    }
}

fn needs_reviews(node: &Node) -> bool {
    use nexti_core::search::Term;
    match node {
        Node::All => false,
        Node::And(v) | Node::Or(v) => v.iter().any(needs_reviews),
        Node::Not(n) => needs_reviews(n),
        Node::Term(Term::Rated { .. } | Term::Introduced(_)) => true,
        Node::Term(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::retrievability;

    #[test]
    fn retrievability_is_ninety_percent_at_stability() {
        assert!((retrievability(10.0, 10.0, 0.1542) - 0.9).abs() < 1e-9);
        assert!((retrievability(0.0, 10.0, 0.1542) - 1.0).abs() < 1e-9);
        assert!(retrievability(30.0, 10.0, 0.1542) < 0.9);
    }
}

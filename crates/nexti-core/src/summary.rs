//! What a study session achieved, for the end-of-session screen: how many
//! answers, which memories grew (from the FSRS stability logged with each
//! review), tomorrow's load and which days this week had any study.
//!
//! Read-only: it looks at the review log and cards and never changes
//! scheduling.

use std::collections::{HashMap, HashSet};

use serde::Serialize;
use time::OffsetDateTime;

use crate::model::{Card, CardId, CardState, Rating, Review, ReviewKind};
use crate::study::DayClock;

/// Stability, in days, past which a card counts as lasting "over a month".
pub const MONTH_DAYS: f32 = 30.0;

/// How many of the cards that grew the most to list.
const TOP_GROWN: usize = 3;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SessionSummary {
    /// Answers given since the session began.
    pub reviews: u32,
    /// Of those, how many were "Again".
    pub again: u32,
    /// Distinct cards answered.
    pub cards: u32,
    /// Time spent answering, from the logged answer times.
    pub minutes: f32,
    /// Cards whose stability went from under 30 days to 30 or more.
    pub month_crossed: u32,
    /// The cards whose stability grew the most, largest first.
    pub grown: Vec<Grown>,
    /// Cards (not new) due on the next study day.
    pub due_tomorrow: u32,
    /// Monday to Sunday of this week: whether any card was answered that day
    /// (whole collection, not just this deck).
    pub week: [bool; 7],
    /// Today's position in `week` (0 = Monday).
    pub today: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Grown {
    pub card: CardId,
    /// Plain text naming the card (its note's sort field).
    pub label: String,
    /// Stability before the session in days (for history imported without
    /// stability, the interval going into the session); `None` for a card
    /// first seen in this session, or when nothing is known.
    pub before: Option<f32>,
    pub after: f32,
    /// True when the card had never been answered before this session.
    pub first: bool,
}

/// Monday-based weekday of a study day (day 0, 1970-01-01, was a Thursday).
pub fn weekday(day: i64) -> u8 {
    (day + 3).rem_euclid(7) as u8
}

/// Summarise the answers given to `deck_cards` since `since`.
///
/// `reviews` is the whole review log (any order); `deck_cards` are the
/// deck's cards (subdecks included); `label` names a card.
pub fn session_summary(
    reviews: &[Review],
    deck_cards: &[Card],
    label: impl Fn(CardId) -> String,
    clock: &DayClock,
    since: OffsetDateTime,
    now: OffsetDateTime,
) -> SessionSummary {
    let in_deck: HashSet<CardId> = deck_cards.iter().map(|c| c.id).collect();
    let mut answers: Vec<&Review> = reviews
        .iter()
        .filter(|r| r.rating.is_some() && r.kind != ReviewKind::Manual)
        .collect();
    answers.sort_by_key(|r| r.reviewed_at);

    // Per card: stability before the session (last logged before `since`)
    // and after it (last logged in the session), and the last rating.
    let mut before: HashMap<CardId, f32> = HashMap::new();
    let mut seen: HashSet<CardId> = HashSet::new();
    let mut after: HashMap<CardId, (f32, Rating)> = HashMap::new();
    let (mut count, mut again, mut ms) = (0u32, 0u32, 0u64);
    for r in &answers {
        if !in_deck.contains(&r.card) {
            continue;
        }
        let stability = r.memory.map(|m| m.stability);
        if r.reviewed_at < since {
            seen.insert(r.card);
            if let Some(s) = stability {
                before.insert(r.card, s);
            }
            continue;
        }
        if r.reviewed_at > now {
            continue;
        }
        count += 1;
        ms += r.taken_ms as u64;
        // History imported from Anki has no stability: fall back to the
        // interval the card had going into its first answer of the session.
        if seen.contains(&r.card) && !before.contains_key(&r.card) && r.last_interval_days > 0.0 {
            before.insert(r.card, r.last_interval_days);
        }
        let rating = r.rating.unwrap_or(Rating::Again);
        if rating == Rating::Again {
            again += 1;
        }
        if let Some(s) = stability {
            after.insert(r.card, (s, rating));
        }
    }

    let month_crossed = after
        .iter()
        .filter(|(id, (s, _))| {
            *s >= MONTH_DAYS
                && match before.get(id) {
                    Some(b) => *b < MONTH_DAYS,
                    // Unknown history (e.g. imported without stability) is
                    // not counted; a card new today is.
                    None => !seen.contains(id),
                }
        })
        .count() as u32;
    let mut grown: Vec<Grown> = after
        .iter()
        .filter(|(_, (_, rating))| *rating != Rating::Again)
        .map(|(id, (s, _))| Grown {
            card: *id,
            label: String::new(),
            before: before.get(id).copied(),
            after: *s,
            first: !seen.contains(id),
        })
        .filter(|g| g.after > g.before.unwrap_or(0.0) && (g.before.is_some() || g.first))
        .collect();
    grown.sort_by(|a, b| {
        let ga = a.after - a.before.unwrap_or(0.0);
        let gb = b.after - b.before.unwrap_or(0.0);
        gb.total_cmp(&ga).then(a.card.0.cmp(&b.card.0))
    });
    grown.truncate(TOP_GROWN);
    for g in &mut grown {
        g.label = label(g.card);
    }

    let today = clock.day(now);
    let due_tomorrow = deck_cards
        .iter()
        .filter(|c| c.state != CardState::New)
        .filter_map(|c| c.due)
        .filter(|d| clock.day(*d) == today + 1)
        .count() as u32;

    let today_wd = weekday(today);
    let monday = today - today_wd as i64;
    let mut week = [false; 7];
    for r in &answers {
        let d = clock.day(r.reviewed_at);
        if (monday..=today).contains(&d) {
            week[(d - monday) as usize] = true;
        }
    }

    SessionSummary {
        reviews: count,
        again,
        cards: after.len() as u32,
        minutes: ms as f32 / 60_000.0,
        month_crossed,
        grown,
        due_tomorrow,
        week,
        today: today_wd,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::*;
    use time::macros::datetime;

    fn review(card: CardId, at: OffsetDateTime, rating: Rating, stability: f32) -> Review {
        Review {
            id: ReviewId::new(),
            card,
            reviewed_at: at,
            rating: Some(rating),
            kind: ReviewKind::Review,
            interval_days: stability,
            last_interval_days: 0.0,
            ease_factor: 5.0,
            taken_ms: 6_000,
            memory: Some(MemoryState {
                stability,
                difficulty: 5.0,
                stability_fast: stability,
            }),
            actor: Actor::User,
        }
    }

    fn card(id: CardId) -> Card {
        Card {
            id,
            note: NoteId::new(),
            deck: DeckId::new(),
            ordinal: 0,
            state: CardState::Review,
            queue: Queue::Active,
            due: None,
            new_position: None,
            interval_days: 1,
            ease_factor: 2.5,
            reps: 1,
            lapses: 0,
            remaining_steps: 0,
            memory: None,
            desired_retention: None,
            last_review: None,
            flags: 0,
        }
    }

    #[test]
    fn weekdays_start_on_monday() {
        let clock = DayClock::default();
        // 2026-12-07 is a Monday.
        assert_eq!(weekday(clock.day(datetime!(2026-12-07 12:00 UTC))), 0);
        assert_eq!(weekday(clock.day(datetime!(2026-12-13 12:00 UTC))), 6);
    }

    #[test]
    fn summarises_a_session() {
        let clock = DayClock::default();
        let since = datetime!(2026-12-09 20:00 UTC); // a Wednesday
        let now = datetime!(2026-12-09 20:10 UTC);
        let (k1, k2, k3, k4, other) = (
            CardId::new(),
            CardId::new(),
            CardId::new(),
            CardId::new(),
            CardId::new(),
        );
        let mut c1 = card(k1);
        c1.due = Some(datetime!(2026-12-10 12:00 UTC));
        let (c2, c3, c4) = (card(k2), card(k3), card(k4));
        let reviews = vec![
            // Monday: some other deck's card, which still counts for the week.
            review(other, datetime!(2026-12-07 09:00 UTC), Rating::Good, 3.0),
            review(k1, datetime!(2026-12-01 09:00 UTC), Rating::Good, 12.0),
            review(k2, datetime!(2026-11-20 09:00 UTC), Rating::Good, 5.0),
            review(k1, datetime!(2026-12-09 20:01 UTC), Rating::Good, 31.0),
            review(k2, datetime!(2026-12-09 20:02 UTC), Rating::Again, 1.0),
            review(k2, datetime!(2026-12-09 20:05 UTC), Rating::Good, 2.0),
            review(k3, datetime!(2026-12-09 20:06 UTC), Rating::Again, 0.5),
            // Imported history without stability, then a pass to 40 days.
            Review {
                memory: None,
                ..review(k4, datetime!(2026-11-01 09:00 UTC), Rating::Good, 0.0)
            },
            Review {
                last_interval_days: 20.0,
                ..review(k4, datetime!(2026-12-09 20:07 UTC), Rating::Good, 40.0)
            },
        ];
        let s = session_summary(
            &reviews,
            &[c1, c2, c3, c4],
            |id| {
                if id == k1 {
                    "first".into()
                } else {
                    "other".into()
                }
            },
            &clock,
            since,
            now,
        );
        assert_eq!(s.reviews, 5);
        assert_eq!(s.again, 2);
        assert_eq!(s.cards, 4);
        // Card 1 crossed; card 4 too, from its 20-day interval (its imported
        // history has no stability).
        assert_eq!(s.month_crossed, 2);
        // Card 2 fell (5 -> 2) and card 3's last answer was Again.
        assert_eq!(s.grown.len(), 2);
        // Largest gain first: card 4 (20 -> 40), then card 1 (12 -> 31).
        assert!(!s.grown[0].first);
        assert_eq!(s.grown[0].before, Some(20.0));
        assert_eq!(s.grown[1].label, "first");
        assert_eq!(s.grown[1].before, Some(12.0));
        assert_eq!(s.due_tomorrow, 1);
        assert_eq!(s.week, [true, false, true, false, false, false, false]);
        assert_eq!(s.today, 2);
        assert!((s.minutes - 0.5).abs() < 1e-4);
    }
}

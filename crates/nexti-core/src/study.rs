//! The study loop's rules (M2.1, M2.2): what is due, in what order, within
//! which daily limits, and what answering a card does. Pure functions over
//! model types; storage calls them and persists the results.
//!
//! Intervals come only from FSRS (`scheduler`). Learning and relearning steps
//! are the user's own preset values, as in Anki with FSRS on. There is no fuzz
//! and no other interval heuristic.

use time::{Duration, OffsetDateTime, UtcOffset};

use crate::model::*;
use crate::scheduler::{DEFAULT_DESIRED_RETENTION, Scheduler};

/// Learning cards due within this window are shown early when nothing else
/// is left today (Anki's "learn ahead limit").
pub const LEARN_AHEAD: Duration = Duration::minutes(20);

/// Where study days begin and end. Anki's default rollover is 4am local time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DayClock {
    pub offset: UtcOffset,
    pub rollover_hour: u8,
}

impl Default for DayClock {
    fn default() -> Self {
        Self {
            offset: UtcOffset::UTC,
            rollover_hour: 4,
        }
    }
}

impl DayClock {
    fn shift(&self) -> i64 {
        self.offset.whole_seconds() as i64 - self.rollover_hour as i64 * 3600
    }

    /// Study day number of a moment (days since the epoch, in local days that
    /// start at the rollover hour).
    pub fn day(&self, t: OffsetDateTime) -> i64 {
        (t.unix_timestamp() + self.shift()).div_euclid(86_400)
    }

    /// The moment a study day starts.
    pub fn day_start(&self, day: i64) -> OffsetDateTime {
        OffsetDateTime::from_unix_timestamp(day * 86_400 - self.shift())
            .unwrap_or(OffsetDateTime::UNIX_EPOCH)
    }
}

/// Default preset values, used for decks without one.
pub fn default_config() -> DeckConfig {
    DeckConfig {
        id: DeckConfigId(uuid::Uuid::nil()),
        name: "Default".into(),
        new_per_day: 20,
        reviews_per_day: 200,
        learn_steps_mins: vec![1.0, 10.0],
        relearn_steps_mins: vec![10.0],
        desired_retention: DEFAULT_DESIRED_RETENTION,
        fsrs_params: Vec::new(),
        max_interval_days: 36_500,
        bury_new_siblings: false,
        bury_review_siblings: false,
        bury_interday_learning_siblings: false,
        leech_threshold: 8,
        leech_suspend: false,
        autoplay_audio: true,
        replay_question_audio: true,
    }
}

/// How a card counts toward today's work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DueKind {
    New,
    Learning,
    Review,
}

/// Classify a card as due today (or not). Learning cards count if due before
/// the day ends; whether they can be shown *now* is checked separately.
pub fn due_kind(card: &Card, clock: &DayClock, now: OffsetDateTime) -> Option<DueKind> {
    if card.queue != Queue::Active {
        return None;
    }
    let today = clock.day(now);
    match card.state {
        CardState::New => Some(DueKind::New),
        CardState::Learning | CardState::Relearning => {
            let due = card.due?;
            (due < clock.day_start(today + 1)).then_some(DueKind::Learning)
        }
        CardState::Review => {
            let due = card.due?;
            (clock.day(due) <= today).then_some(DueKind::Review)
        }
    }
}

/// What has been studied today in a deck tree, for daily limits.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StudiedToday {
    pub new: u32,
    pub review: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DueCounts {
    pub new: u32,
    pub learning: u32,
    pub review: u32,
}

impl DueCounts {
    pub fn total(&self) -> u32 {
        self.new + self.learning + self.review
    }
}

/// Due counts within the preset's daily limits.
pub fn due_counts(
    cards: &[Card],
    config: &DeckConfig,
    studied: StudiedToday,
    clock: &DayClock,
    now: OffsetDateTime,
) -> DueCounts {
    let mut c = DueCounts::default();
    for card in cards {
        match due_kind(card, clock, now) {
            Some(DueKind::New) => c.new += 1,
            Some(DueKind::Learning) => c.learning += 1,
            Some(DueKind::Review) => c.review += 1,
            None => {}
        }
    }
    c.new = c.new.min(config.new_per_day.saturating_sub(studied.new));
    c.review = c
        .review
        .min(config.reviews_per_day.saturating_sub(studied.review));
    c
}

/// The next card to show: learning cards that are due now, then reviews,
/// then new cards (Anki's default order), then learning cards due within the
/// learn-ahead window. `None` means done for today.
pub fn next_card<'a>(
    cards: &'a [Card],
    config: &DeckConfig,
    studied: StudiedToday,
    clock: &DayClock,
    now: OffsetDateTime,
) -> Option<&'a Card> {
    let counts = due_counts(cards, config, studied, clock, now);
    let due_now = |c: &&Card| c.due.is_some_and(|d| d <= now);
    let learning = |c: &&Card| due_kind(c, clock, now) == Some(DueKind::Learning);

    if let Some(c) = cards
        .iter()
        .filter(learning)
        .filter(due_now)
        .min_by_key(|c| c.due)
    {
        return Some(c);
    }
    if counts.review > 0
        && let Some(c) = cards
            .iter()
            .filter(|c| due_kind(c, clock, now) == Some(DueKind::Review))
            .min_by_key(|c| (c.due, c.id))
    {
        return Some(c);
    }
    if counts.new > 0
        && let Some(c) = cards
            .iter()
            .filter(|c| due_kind(c, clock, now) == Some(DueKind::New))
            .min_by_key(|c| (c.new_position.unwrap_or(u32::MAX), c.ordinal, c.id))
    {
        return Some(c);
    }
    cards
        .iter()
        .filter(learning)
        .filter(|c| c.due.is_some_and(|d| d <= now + LEARN_AHEAD))
        .min_by_key(|c| c.due)
}

/// The result of answering a card.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    pub card: Card,
    pub review: Review,
    /// The card just became a leech (lapses reached the threshold).
    pub leech: bool,
}

/// Preview of each button's outcome, for showing intervals on the buttons.
pub fn preview(
    card: &Card,
    config: &DeckConfig,
    clock: &DayClock,
    now: OffsetDateTime,
) -> [(Rating, Duration); 4] {
    [Rating::Again, Rating::Hard, Rating::Good, Rating::Easy].map(|r| {
        let a = answer(card, r, config, clock, now, Actor::User, 0);
        // Review intervals are whole days (due at a day's start, which may be
        // only hours away); show them as days, like Anki.
        let shown = match a.card.state {
            CardState::Review => Duration::days(a.card.interval_days as i64),
            _ => a.card.due.unwrap_or(now) - now,
        };
        (r, shown)
    })
}

/// Answer a card: new scheduling state from FSRS plus the preset's steps, and
/// the review log entry to append.
pub fn answer(
    card: &Card,
    rating: Rating,
    config: &DeckConfig,
    clock: &DayClock,
    now: OffsetDateTime,
    actor: Actor,
    taken_ms: u32,
) -> Answer {
    let retention = card.desired_retention.unwrap_or(config.desired_retention);
    let scheduler = Scheduler::new(&config.fsrs_params, retention)
        .or_else(|_| Scheduler::with_defaults())
        .expect("default FSRS parameters are valid");

    let elapsed = card
        .last_review
        .map(|t| (clock.day(now) - clock.day(t)).max(0) as u32)
        .unwrap_or(0);
    let next = scheduler
        .next(card.memory, elapsed, rating)
        .expect("FSRS accepts any rating");

    let mut c = card.clone();
    c.memory = Some(next.memory);
    c.reps += 1;
    c.last_review = Some(now);
    c.new_position = None;

    let review_days = |interval: f32| -> u32 {
        (interval.round() as u32).clamp(1, config.max_interval_days.max(1))
    };
    let graduate = |c: &mut Card, interval: f32| {
        let days = review_days(interval);
        c.state = CardState::Review;
        c.interval_days = days;
        c.remaining_steps = 0;
        c.due = Some(clock.day_start(clock.day(now) + days as i64));
    };
    let step = |c: &mut Card, mins: f32, left: usize| {
        c.remaining_steps = left as u32;
        c.due = Some(now + Duration::seconds_f32(mins * 60.0));
    };

    let before = card.state;
    let kind = match before {
        CardState::New | CardState::Learning => ReviewKind::Learn,
        CardState::Review => ReviewKind::Review,
        CardState::Relearning => ReviewKind::Relearn,
    };
    let mut leech = false;

    match before {
        CardState::New | CardState::Learning | CardState::Relearning => {
            let steps = if before == CardState::Relearning {
                &config.relearn_steps_mins
            } else {
                &config.learn_steps_mins
            };
            if before == CardState::New {
                c.state = CardState::Learning;
                c.remaining_steps = steps.len() as u32;
            }
            // Index of the step the card is on.
            let left = (c.remaining_steps as usize).min(steps.len());
            let at = steps.len() - left;
            match rating {
                _ if steps.is_empty() => graduate(&mut c, next.interval_days),
                Rating::Easy => graduate(&mut c, next.interval_days),
                Rating::Again => step(&mut c, steps[0], steps.len()),
                Rating::Hard => {
                    let mins = if at == 0 && steps.len() > 1 {
                        (steps[0] + steps[1]) / 2.0
                    } else if at == 0 {
                        steps[0] * 1.5
                    } else {
                        steps[at.min(steps.len() - 1)]
                    };
                    step(&mut c, mins, left.max(1));
                }
                Rating::Good => {
                    if at + 1 >= steps.len() {
                        graduate(&mut c, next.interval_days);
                    } else {
                        step(&mut c, steps[at + 1], left - 1);
                    }
                }
            }
        }
        CardState::Review => match rating {
            Rating::Again => {
                c.lapses += 1;
                leech = config.leech_threshold > 0
                    && c.lapses >= config.leech_threshold
                    && (c.lapses - config.leech_threshold)
                        .is_multiple_of((config.leech_threshold / 2).max(1));
                if leech && config.leech_suspend {
                    c.queue = Queue::Suspended;
                }
                if config.relearn_steps_mins.is_empty() {
                    graduate(&mut c, next.interval_days);
                } else {
                    c.state = CardState::Relearning;
                    let steps = &config.relearn_steps_mins;
                    step(&mut c, steps[0], steps.len());
                }
            }
            _ => graduate(&mut c, next.interval_days),
        },
    }

    let interval_days = match c.state {
        CardState::Review => c.interval_days as f32,
        _ => c
            .due
            .map(|d| (d - now).as_seconds_f32() / 86_400.0)
            .unwrap_or(0.0),
    };
    let last_interval_days = match before {
        CardState::Review => card.interval_days as f32,
        _ => 0.0,
    };
    let review = Review {
        id: ReviewId(uuid::Uuid::now_v7()),
        card: card.id,
        reviewed_at: now,
        rating: Some(rating),
        kind,
        interval_days,
        last_interval_days,
        ease_factor: card.ease_factor,
        taken_ms,
        memory: c.memory,
        actor,
    };
    Answer {
        card: c,
        review,
        leech,
    }
}

/// Human-friendly interval for answer buttons: "<1m", "10m", "3h", "4d", "2.1mo", "1.5y".
pub fn format_interval(d: Duration) -> String {
    let secs = d.whole_seconds().max(0) as f64;
    if secs < 60.0 {
        "<1m".into()
    } else if secs < 3600.0 {
        format!("{}m", (secs / 60.0).round())
    } else if secs < 86_400.0 {
        format!("{}h", (secs / 3600.0).round())
    } else if secs < 30.0 * 86_400.0 {
        format!("{}d", (secs / 86_400.0).round())
    } else if secs < 365.0 * 86_400.0 {
        format!("{:.1}mo", secs / (30.0 * 86_400.0))
    } else {
        format!("{:.1}y", secs / (365.0 * 86_400.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    fn card(state: CardState) -> Card {
        Card {
            id: CardId::new(),
            note: NoteId::new(),
            deck: DeckId::new(),
            ordinal: 0,
            state,
            queue: Queue::Active,
            due: None,
            new_position: Some(1),
            interval_days: 0,
            ease_factor: 2.5,
            reps: 0,
            lapses: 0,
            remaining_steps: 0,
            memory: None,
            desired_retention: None,
            last_review: None,
            flags: 0,
        }
    }

    const NOW: OffsetDateTime = datetime!(2026-12-06 12:00 UTC);

    #[test]
    fn day_clock_rolls_over_at_4am() {
        let clock = DayClock::default();
        let before = clock.day(datetime!(2026-12-06 03:59 UTC));
        let after = clock.day(datetime!(2026-12-06 04:00 UTC));
        assert_eq!(after, before + 1);
        assert_eq!(clock.day_start(after), datetime!(2026-12-06 04:00 UTC));
        let london_summer = DayClock {
            offset: UtcOffset::from_hms(1, 0, 0).unwrap(),
            rollover_hour: 4,
        };
        assert_eq!(
            london_summer.day_start(london_summer.day(datetime!(2026-07-01 12:00 UTC))),
            datetime!(2026-07-01 03:00 UTC)
        );
    }

    #[test]
    fn new_card_walks_learning_steps_then_graduates() {
        let cfg = default_config();
        let clock = DayClock::default();
        let c = card(CardState::New);

        let a = answer(&c, Rating::Good, &cfg, &clock, NOW, Actor::User, 0);
        assert_eq!(a.card.state, CardState::Learning);
        assert_eq!(a.card.due, Some(NOW + Duration::minutes(10)));
        assert_eq!(a.review.kind, ReviewKind::Learn);

        let again = answer(&a.card, Rating::Again, &cfg, &clock, NOW, Actor::User, 0);
        assert_eq!(again.card.due, Some(NOW + Duration::minutes(1)));

        let later = NOW + Duration::minutes(10);
        let g = answer(&a.card, Rating::Good, &cfg, &clock, later, Actor::User, 0);
        assert_eq!(g.card.state, CardState::Review);
        assert!(g.card.interval_days >= 1);
        // Due at the start of a later study day.
        let due = g.card.due.unwrap();
        assert_eq!(clock.day_start(clock.day(due)), due);
        assert!(clock.day(due) > clock.day(later));
    }

    #[test]
    fn easy_graduates_new_cards_immediately() {
        let a = answer(
            &card(CardState::New),
            Rating::Easy,
            &default_config(),
            &DayClock::default(),
            NOW,
            Actor::User,
            0,
        );
        assert_eq!(a.card.state, CardState::Review);
        assert!(a.card.memory.is_some());
    }

    #[test]
    fn lapse_goes_to_relearning_and_counts() {
        let cfg = default_config();
        let clock = DayClock::default();
        let mut c = card(CardState::Review);
        c.interval_days = 10;
        c.memory = Some(MemoryState {
            stability: 10.0,
            difficulty: 5.0,
            stability_fast: 10.0,
        });
        c.last_review = Some(NOW - Duration::days(10));
        c.due = Some(NOW);
        let a = answer(&c, Rating::Again, &cfg, &clock, NOW, Actor::User, 0);
        assert_eq!(a.card.state, CardState::Relearning);
        assert_eq!(a.card.lapses, 1);
        assert_eq!(a.review.kind, ReviewKind::Review);
        assert_eq!(a.review.last_interval_days, 10.0);
        assert!(a.card.memory.unwrap().stability < 10.0);

        let good = answer(&c, Rating::Good, &cfg, &clock, NOW, Actor::User, 0);
        assert!(good.card.interval_days > 10, "{}", good.card.interval_days);
    }

    #[test]
    fn queue_order_and_limits() {
        let clock = DayClock::default();
        let mut cfg = default_config();
        cfg.new_per_day = 1;

        let mut review = card(CardState::Review);
        review.due = Some(clock.day_start(clock.day(NOW)));
        let mut learning = card(CardState::Learning);
        learning.due = Some(NOW - Duration::minutes(1));
        let new1 = card(CardState::New);
        let mut new2 = card(CardState::New);
        new2.new_position = Some(2);
        let mut suspended = card(CardState::New);
        suspended.queue = Queue::Suspended;
        let mut future = card(CardState::Review);
        future.due = Some(clock.day_start(clock.day(NOW) + 3));

        let cards = vec![
            new2,
            future,
            suspended,
            review.clone(),
            new1.clone(),
            learning.clone(),
        ];
        let counts = due_counts(&cards, &cfg, StudiedToday::default(), &clock, NOW);
        assert_eq!(
            counts,
            DueCounts {
                new: 1,
                learning: 1,
                review: 1
            }
        );

        let pick =
            |cards: &[Card], studied| next_card(cards, &cfg, studied, &clock, NOW).map(|c| c.id);
        assert_eq!(pick(&cards, StudiedToday::default()), Some(learning.id));
        let rest: Vec<_> = cards
            .iter()
            .filter(|c| c.id != learning.id)
            .cloned()
            .collect();
        assert_eq!(pick(&rest, StudiedToday::default()), Some(review.id));
        let rest: Vec<_> = rest.into_iter().filter(|c| c.id != review.id).collect();
        assert_eq!(pick(&rest, StudiedToday::default()), Some(new1.id));
        // New limit used up: nothing left.
        assert_eq!(pick(&rest, StudiedToday { new: 1, review: 0 }), None);
    }

    #[test]
    fn learn_ahead_when_nothing_else_is_left() {
        let clock = DayClock::default();
        let mut soon = card(CardState::Learning);
        soon.due = Some(NOW + Duration::minutes(5));
        let cards = [soon.clone()];
        let picked = next_card(
            &cards,
            &default_config(),
            StudiedToday::default(),
            &clock,
            NOW,
        );
        assert_eq!(picked.map(|c| c.id), Some(soon.id));
    }

    #[test]
    fn preview_intervals_grow_with_the_button() {
        let p = preview(
            &card(CardState::New),
            &default_config(),
            &DayClock::default(),
            NOW,
        );
        assert!(p[0].1 <= p[1].1 && p[1].1 <= p[2].1 && p[2].1 <= p[3].1);
        assert_eq!(format_interval(p[0].1), "1m");
        assert_eq!(format_interval(Duration::days(45)), "1.5mo");
    }
}

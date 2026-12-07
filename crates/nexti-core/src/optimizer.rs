//! FSRS parameter optimisation from the user's own review history (M2.5),
//! and the plain-language "why is this due" explanation (M2.6).
//!
//! Training runs `fsrs-rs` on FSRS-6, the version the scheduler uses. It
//! only changes the parameters FSRS itself uses; intervals still come from
//! FSRS alone.

use fsrs::{
    ComputeParametersInput, ComputeParametersVersion, FSRS, FSRS6_DEFAULT_PARAMETERS, FSRSItem,
    FSRSReview,
};
use time::OffsetDateTime;

use crate::model::*;
use crate::study::DayClock;

/// One answer, as the optimiser needs it.
#[derive(Debug, Clone, Copy)]
pub struct Answer {
    pub at: OffsetDateTime,
    pub rating: Rating,
}

/// Build training items from each card's answers (oldest first). Like Anki,
/// each review after the first that falls on a later day than the one
/// before becomes an item holding the history up to it; delta_t is in whole
/// study days. A card's history restarts after a manual reset.
pub fn training_items(cards: &[Vec<Answer>], clock: &DayClock) -> Vec<FSRSItem> {
    let mut items = Vec::new();
    for answers in cards {
        let mut reviews: Vec<FSRSReview> = Vec::new();
        let mut last_day: Option<i64> = None;
        for a in answers {
            let day = clock.day(a.at);
            let delta = last_day.map_or(0, |d| (day - d).max(0));
            reviews.push(FSRSReview {
                rating: a.rating as u32,
                delta_t: delta as f32,
            });
            last_day = Some(day);
            if reviews.len() > 1 && delta > 0 {
                items.push(FSRSItem {
                    reviews: reviews.clone(),
                });
            }
        }
    }
    items
}

#[derive(Debug, Clone, PartialEq)]
pub struct Optimized {
    pub params: Vec<f32>,
    /// Log loss of the old and new parameters on the same history (lower is
    /// better).
    pub log_loss_before: f32,
    pub log_loss_after: f32,
    pub rmse_before: f32,
    pub rmse_after: f32,
    pub items: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum OptimizeError {
    #[error(
        "not enough review history to optimise yet (have {have} usable reviews; FSRS needs a few hundred)"
    )]
    NotEnoughData { have: usize },
    #[error("optimiser failed: {0}")]
    Fsrs(#[from] fsrs::FSRSError),
}

/// Train FSRS-6 parameters on `items`, starting from `current` (or the
/// defaults). Keeps the current parameters if training would make them
/// worse on this history.
pub fn optimize(items: Vec<FSRSItem>, current: &[f32]) -> Result<Optimized, OptimizeError> {
    let n = items.len();
    if n < 8 {
        return Err(OptimizeError::NotEnoughData { have: n });
    }
    let current: Vec<f32> = if current.len() == FSRS6_DEFAULT_PARAMETERS.len() {
        current.to_vec()
    } else {
        FSRS6_DEFAULT_PARAMETERS.to_vec()
    };
    let before = FSRS::new(&current)?.evaluate(items.clone(), |_| true)?;
    let params = match fsrs::compute_parameters(ComputeParametersInput {
        train_set: items.clone(),
        model_version: ComputeParametersVersion::Fsrs6,
        enable_short_term: true,
        ..Default::default()
    }) {
        Ok(p) => p,
        Err(fsrs::FSRSError::NotEnoughData) => {
            return Err(OptimizeError::NotEnoughData { have: n });
        }
        Err(e) => return Err(e.into()),
    };
    let after = FSRS::new(&params)?.evaluate(items, |_| true)?;
    let keep_old = after.log_loss > before.log_loss;
    Ok(Optimized {
        params: if keep_old { current } else { params },
        log_loss_before: before.log_loss,
        log_loss_after: if keep_old {
            before.log_loss
        } else {
            after.log_loss
        },
        rmse_before: before.rmse_bins,
        rmse_after: if keep_old {
            before.rmse_bins
        } else {
            after.rmse_bins
        },
        items: n,
    })
}

/// FSRS-6 forgetting curve: chance of recall after `days` for a memory with
/// `stability` (days until recall falls to 90%).
pub fn retrievability(days: f64, stability: f64, params: &[f32]) -> f64 {
    let decay = params
        .get(20)
        .copied()
        .unwrap_or(FSRS6_DEFAULT_PARAMETERS[20]) as f64;
    if stability <= 0.0 {
        return 0.0;
    }
    let factor = 0.9f64.powf(-1.0 / decay) - 1.0;
    (1.0 + factor * days.max(0.0) / stability).powf(-decay)
}

fn days_phrase(d: f64) -> String {
    if d < 1.0 {
        let h = (d * 24.0).round().max(1.0);
        format!("{h} hour{}", if h == 1.0 { "" } else { "s" })
    } else if d < 60.0 {
        let n = d.round();
        format!("{n} day{}", if n == 1.0 { "" } else { "s" })
    } else if d < 730.0 {
        format!("{:.1} months", d / 30.4)
    } else {
        format!("{:.1} years", d / 365.25)
    }
}

/// Explain in plain language why a card is due when it is.
pub fn why_due(card: &Card, config: &DeckConfig, now: OffsetDateTime, clock: &DayClock) -> String {
    let retention = card.desired_retention.unwrap_or(config.desired_retention);
    let pct = |r: f64| format!("{:.0}%", r * 100.0);
    match card.queue {
        Queue::Suspended => {
            return "This card is suspended, so it is never due until you unsuspend it.".into();
        }
        Queue::BuriedSibling => {
            return "This card is buried until tomorrow because you studied a sibling card from the same note today.".into();
        }
        Queue::BuriedManual => return "You buried this card; it comes back tomorrow.".into(),
        Queue::Active => {}
    }
    if card.state == CardState::New {
        return format!(
            "This card is new. New cards are introduced in order, up to {} a day for this deck.",
            config.new_per_day
        );
    }
    let Some(due) = card.due else {
        return "This card has no due date.".into();
    };
    let when = {
        let days = clock.day(due) - clock.day(now);
        match days {
            d if d < 0 => format!("It was due {} ago", days_phrase(-d as f64)),
            0 => "It is due today".into(),
            1 => "It is due tomorrow".into(),
            d => format!("It is due in {}", days_phrase(d as f64)),
        }
    };
    if matches!(card.state, CardState::Learning | CardState::Relearning) {
        let steps = if card.state == CardState::Learning {
            &config.learn_steps_mins
        } else {
            &config.relearn_steps_mins
        };
        return format!(
            "{when}. It is in {} with {} of {} short steps left, so it comes back within the day before FSRS takes over.",
            if card.state == CardState::Learning {
                "learning"
            } else {
                "relearning after a lapse"
            },
            card.remaining_steps.min(steps.len() as u32),
            steps.len()
        );
    }
    let Some(memory) = card.memory else {
        return format!(
            "{when}, {} after its last review.",
            days_phrase(card.interval_days as f64)
        );
    };
    let s = memory.stability as f64;
    let mut out = format!(
        "{when}. FSRS estimates this memory's stability at {} (the time it takes for your chance of recalling it to fall to 90%).",
        days_phrase(s)
    );
    out.push_str(&format!(
        " Your retention target is {}, so it was scheduled {} after the last review, when recall is expected to drop to that level.",
        pct(retention as f64),
        days_phrase(card.interval_days as f64)
    ));
    if let Some(last) = card.last_review {
        let elapsed = (now - last).as_seconds_f64() / 86_400.0;
        let r = retrievability(elapsed, s, &config.fsrs_params);
        out.push_str(&format!(
            " It was last reviewed {} ago; your chance of recalling it now is about {}.",
            days_phrase(elapsed),
            pct(r)
        ));
    }
    if card.lapses > 0 {
        out.push_str(&format!(
            " You have forgotten it {} time{}, which lowers its stability.",
            card.lapses,
            if card.lapses == 1 { "" } else { "s" }
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::Duration;

    #[test]
    fn items_skip_same_day_reviews() {
        let clock = DayClock::default();
        let t0 = OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap();
        let a = |d: i64, h: i64, r| Answer {
            at: t0 + Duration::days(d) + Duration::hours(h),
            rating: r,
        };
        let cards = vec![vec![
            a(0, 0, Rating::Good),
            a(0, 1, Rating::Good),
            a(3, 0, Rating::Good),
            a(10, 0, Rating::Again),
        ]];
        let items = training_items(&cards, &clock);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].reviews.len(), 3);
        assert_eq!(items[0].reviews[0].delta_t, 0.0);
        assert_eq!(items[0].reviews[2].delta_t, 3.0);
        assert_eq!(items[1].reviews[3].delta_t, 7.0);
    }

    #[test]
    fn optimizer_learns_from_synthetic_history() {
        // A learner who remembers well: mostly Good with growing gaps.
        let clock = DayClock::default();
        let t0 = OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap();
        let mut cards = Vec::new();
        for c in 0..300i64 {
            let mut t = t0 + Duration::minutes(c);
            let mut gap = 1i64;
            let mut answers = vec![Answer {
                at: t,
                rating: Rating::Good,
            }];
            for k in 0..6 {
                t += Duration::days(gap);
                let rating = if (c + k) % 9 == 0 {
                    Rating::Again
                } else {
                    Rating::Good
                };
                answers.push(Answer { at: t, rating });
                gap = if rating == Rating::Again { 1 } else { gap * 3 };
            }
            cards.push(answers);
        }
        let items = training_items(&cards, &clock);
        let out = optimize(items, &[]).unwrap();
        assert_eq!(out.params.len(), 21);
        assert!(out.log_loss_after <= out.log_loss_before);
    }

    #[test]
    fn not_enough_data() {
        assert!(matches!(
            optimize(Vec::new(), &[]),
            Err(OptimizeError::NotEnoughData { have: 0 })
        ));
    }

    #[test]
    fn recall_is_ninety_percent_at_stability() {
        assert!((retrievability(10.0, 10.0, &[]) - 0.9).abs() < 1e-6);
    }
}

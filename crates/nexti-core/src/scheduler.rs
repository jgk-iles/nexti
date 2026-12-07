//! Deterministic FSRS scheduling via `fsrs-rs`. An LLM never picks intervals.

use fsrs::{FSRS, FSRS6_DEFAULT_PARAMETERS, MemoryState as FsrsMemory};

use crate::model::{MemoryState, Rating};

pub const DEFAULT_DESIRED_RETENTION: f32 = 0.9;

#[derive(Debug, Clone, Copy)]
pub struct Scheduled {
    pub memory: MemoryState,
    pub interval_days: f32,
}

pub struct Scheduler {
    fsrs: FSRS,
    desired_retention: f32,
}

impl Scheduler {
    /// Scheduler with FSRS-6 default parameters (the scoping doc's choice until
    /// FSRS-7 is stable; fsrs-rs 7 defaults to FSRS-7). Per-user optimized parameters
    /// replace these once the optimizer has run (milestone M2).
    pub fn with_defaults() -> Result<Self, fsrs::FSRSError> {
        Self::new(&FSRS6_DEFAULT_PARAMETERS, DEFAULT_DESIRED_RETENTION)
    }

    /// Empty `params` means the FSRS-6 defaults (fsrs-rs itself would pick
    /// FSRS-7's).
    pub fn new(params: &[f32], desired_retention: f32) -> Result<Self, fsrs::FSRSError> {
        let params = if params.is_empty() {
            &FSRS6_DEFAULT_PARAMETERS[..]
        } else {
            params
        };
        Ok(Self {
            fsrs: FSRS::new(params)?,
            desired_retention,
        })
    }

    /// Next state for a card given its current memory and days since last review.
    pub fn next(
        &self,
        memory: Option<MemoryState>,
        days_elapsed: u32,
        rating: Rating,
    ) -> Result<Scheduled, fsrs::FSRSError> {
        let current = memory.map(|m| FsrsMemory {
            stability: m.stability,
            difficulty: m.difficulty,
            stability_fast: m.stability_fast,
        });
        let next = self
            .fsrs
            .next_states(current, self.desired_retention, days_elapsed)?;
        let item = match rating {
            Rating::Again => next.again,
            Rating::Hard => next.hard,
            Rating::Good => next.good,
            Rating::Easy => next.easy,
        };
        Ok(Scheduled {
            memory: MemoryState {
                stability: item.memory.stability,
                difficulty: item.memory.difficulty,
                stability_fast: item.memory.stability_fast,
            },
            interval_days: item.interval,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn good_grows_interval() {
        let s = Scheduler::with_defaults().unwrap();
        let first = s.next(None, 0, Rating::Good).unwrap();
        let second = s
            .next(
                Some(first.memory),
                first.interval_days.round() as u32,
                Rating::Good,
            )
            .unwrap();
        assert!(second.interval_days > first.interval_days);
    }
}

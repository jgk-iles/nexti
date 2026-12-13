//! The review calendar: answers per study day for one calendar year, with
//! the streak and consistency figures shown under the deck list.
//!
//! Days are study days ([`DayClock::day`]), so a review at 2am counts toward
//! the day before when the rollover is 4am, as it does for due dates.

use std::collections::BTreeMap;

use serde::Serialize;
use time::{Date, Month};

use crate::study::DayClock;

/// Julian day number of 1970-01-01, the study clock's day 0.
const EPOCH_JULIAN: i32 = 2_440_588;

/// The calendar date of a study day.
pub fn date_of(day: i64) -> Date {
    Date::from_julian_day(EPOCH_JULIAN + day as i32).unwrap_or(Date::MIN)
}

/// The study day that falls on a calendar date.
pub fn day_of(date: Date) -> i64 {
    (date.to_julian_day() - EPOCH_JULIAN) as i64
}

/// What was studied on one day: answers and the time they took.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DayTotal {
    pub reviews: u32,
    pub ms: u64,
}

/// One year of the review calendar.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ReviewCalendar {
    pub year: i32,
    /// The earliest year with any reviews (this year if there are none),
    /// and the current year: the range a year picker can move in.
    pub first_year: i32,
    pub this_year: i32,
    /// 1 January of `year`, as YYYY-MM-DD.
    pub start: String,
    /// Weekday of 1 January, 0 = Monday.
    pub start_weekday: u8,
    /// Answers on each day of the year, from 1 January.
    pub days: Vec<u32>,
    /// Index of today in `days`, when `year` is this year.
    pub today: Option<usize>,
    /// Figures for `year`, counting only days up to today and from the
    /// first review on.
    pub year_stats: YearStats,
    /// Most consecutive days with reviews, ever.
    pub longest_streak: u32,
    /// Consecutive days with reviews up to today. Today not studied yet
    /// does not break it: it counts up to yesterday until the day ends.
    pub current_streak: u32,
    pub today_reviews: u32,
    pub today_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct YearStats {
    pub reviews: u32,
    pub days_studied: u32,
    /// Days that could have been studied: from 1 January (or the first
    /// review, if later) to today (or 31 December, for past years).
    pub days_elapsed: u32,
    /// Average answers on the days studied.
    pub daily_average: f32,
    /// `days_studied / days_elapsed`, 0 to 1.
    pub studied_share: f32,
}

/// Build the calendar for `year` (`None` = this year) from per-day totals
/// keyed by study day.
pub fn build(
    totals: &BTreeMap<i64, DayTotal>,
    year: Option<i32>,
    clock: &DayClock,
    now: time::OffsetDateTime,
) -> ReviewCalendar {
    let today = clock.day(now);
    let this_year = date_of(today).year();
    let first_day = totals.iter().find(|(_, t)| t.reviews > 0).map(|(d, _)| *d);
    let first_year = first_day.map_or(this_year, |d| date_of(d).year().min(this_year));
    let year = year.unwrap_or(this_year).clamp(first_year, this_year);

    let jan1 = Date::from_calendar_date(year, Month::January, 1).unwrap_or(Date::MIN);
    let dec31 = Date::from_calendar_date(year, Month::December, 31).unwrap_or(Date::MIN);
    let (start, end) = (day_of(jan1), day_of(dec31));
    let count = |d: i64| totals.get(&d).map_or(0, |t| t.reviews);
    let days: Vec<u32> = (start..=end).map(count).collect();

    let mut year_stats = YearStats::default();
    if let Some(first) = first_day {
        let from = start.max(first);
        let to = end.min(today);
        if from <= to {
            year_stats.days_elapsed = (to - from + 1) as u32;
            for d in from..=to {
                let n = count(d);
                year_stats.reviews += n;
                year_stats.days_studied += (n > 0) as u32;
            }
        }
    }
    if year_stats.days_studied > 0 {
        year_stats.daily_average = year_stats.reviews as f32 / year_stats.days_studied as f32;
    }
    if year_stats.days_elapsed > 0 {
        year_stats.studied_share = year_stats.days_studied as f32 / year_stats.days_elapsed as f32;
    }

    let mut longest = 0u32;
    let mut run = 0u32;
    let mut prev: Option<i64> = None;
    for (&d, t) in totals.range(..=today) {
        if t.reviews == 0 {
            continue;
        }
        run = if prev == Some(d - 1) { run + 1 } else { 1 };
        longest = longest.max(run);
        prev = Some(d);
    }
    let current_streak = match prev {
        Some(last) if last >= today - 1 => run,
        _ => 0,
    };

    let today_total = totals.get(&today).copied().unwrap_or_default();
    ReviewCalendar {
        year,
        first_year,
        this_year,
        start: format!(
            "{:04}-{:02}-{:02}",
            jan1.year(),
            jan1.month() as u8,
            jan1.day()
        ),
        start_weekday: jan1.weekday().number_days_from_monday(),
        days,
        today: (start..=end)
            .contains(&today)
            .then(|| (today - start) as usize),
        year_stats,
        longest_streak: longest,
        current_streak,
        today_reviews: today_total.reviews,
        today_ms: today_total.ms,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    fn totals(days: &[(i64, u32)]) -> BTreeMap<i64, DayTotal> {
        days.iter()
            .map(|&(d, n)| {
                (
                    d,
                    DayTotal {
                        reviews: n,
                        ms: n as u64 * 10_000,
                    },
                )
            })
            .collect()
    }

    // 2026-12-08 at noon UTC; with the default clock that is study day
    // `day_of(2026-12-08)`.
    const NOW: time::OffsetDateTime = datetime!(2026-12-08 12:00 UTC);

    fn today() -> i64 {
        day_of(time::macros::date!(2026 - 12 - 08))
    }

    #[test]
    fn dates_round_trip_through_study_days() {
        assert_eq!(date_of(0), time::macros::date!(1970 - 01 - 01));
        let d = time::macros::date!(2024 - 02 - 29);
        assert_eq!(date_of(day_of(d)), d);
        assert_eq!(DayClock::default().day(NOW), today());
    }

    #[test]
    fn early_morning_reviews_count_for_the_day_before() {
        let clock = DayClock::default();
        let t = datetime!(2026-12-08 02:30 UTC);
        assert_eq!(date_of(clock.day(t)), time::macros::date!(2026 - 12 - 07));
    }

    #[test]
    fn fills_the_year_and_marks_today() {
        let t = today();
        let cal = build(
            &totals(&[(t, 5), (t - 1, 3)]),
            None,
            &DayClock::default(),
            NOW,
        );
        assert_eq!(cal.year, 2026);
        assert_eq!(cal.start, "2026-01-01");
        assert_eq!(cal.start_weekday, 3); // Thursday
        assert_eq!(cal.days.len(), 365);
        let i = cal.today.unwrap();
        assert_eq!(i, 341);
        assert_eq!((cal.days[i], cal.days[i - 1]), (5, 3));
        assert_eq!(cal.today_reviews, 5);
        assert_eq!(cal.today_ms, 50_000);
    }

    #[test]
    fn streaks_survive_until_today_ends() {
        let t = today();
        let clock = DayClock::default();
        // Studied the three days before today, and a longer run in spring.
        let mut days: Vec<(i64, u32)> = (1..=3).map(|k| (t - k, 10)).collect();
        days.extend((100..105).map(|k| (t - k, 1)));
        let cal = build(&totals(&days), None, &clock, NOW);
        assert_eq!(cal.current_streak, 3);
        assert_eq!(cal.longest_streak, 5);
        // Studying today extends it.
        days.push((t, 1));
        let cal = build(&totals(&days), None, &clock, NOW);
        assert_eq!(cal.current_streak, 4);
        // A missed yesterday breaks it.
        let cal = build(&totals(&[(t - 2, 1)]), None, &clock, NOW);
        assert_eq!(cal.current_streak, 0);
        assert_eq!(cal.longest_streak, 1);
    }

    #[test]
    fn year_stats_start_at_the_first_review() {
        let t = today();
        // First review 10 days ago; studied on 4 of the 11 days to today.
        let cal = build(
            &totals(&[(t - 10, 20), (t - 7, 10), (t - 3, 6), (t, 4), (t - 5, 0)]),
            None,
            &DayClock::default(),
            NOW,
        );
        let s = &cal.year_stats;
        assert_eq!(s.days_elapsed, 11);
        assert_eq!(s.days_studied, 4);
        assert_eq!(s.reviews, 40);
        assert_eq!(s.daily_average, 10.0);
        assert!((s.studied_share - 4.0 / 11.0).abs() < 1e-6);
    }

    #[test]
    fn years_are_clamped_to_those_with_history() {
        let clock = DayClock::default();
        let old = day_of(time::macros::date!(2024 - 06 - 15));
        let cal = build(&totals(&[(old, 7)]), Some(2020), &clock, NOW);
        assert_eq!(
            (cal.year, cal.first_year, cal.this_year),
            (2024, 2024, 2026)
        );
        assert_eq!(cal.days.len(), 366);
        assert_eq!(cal.today, None);
        assert_eq!(cal.year_stats.days_elapsed, 200); // 15 Jun to 31 Dec
        assert_eq!(cal.year_stats.days_studied, 1);
        let cal = build(&totals(&[(old, 7)]), Some(2030), &clock, NOW);
        assert_eq!(cal.year, 2026);
        assert_eq!(cal.year_stats.days_studied, 0);
        assert_eq!(cal.current_streak, 0);
        // No history at all: this year, all zeros.
        let cal = build(&BTreeMap::new(), Some(2020), &clock, NOW);
        assert_eq!((cal.year, cal.first_year), (2026, 2026));
        assert_eq!(cal.year_stats, YearStats::default());
    }
}

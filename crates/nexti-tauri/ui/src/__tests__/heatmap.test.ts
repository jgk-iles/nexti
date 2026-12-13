import { describe, expect, it } from 'vitest';
import { cellAt, dateAt, dayCaption, levels, monthLabels, statFigures, todayLine, weekCount } from '../heatmap';
import type { ReviewCalendar } from '../types';

const cal = (over: Partial<ReviewCalendar> = {}): ReviewCalendar => ({
  year: 2026, first_year: 2025, this_year: 2026, start: '2026-01-01', start_weekday: 3,
  days: Array(365).fill(0), today: 341,
  year_stats: { reviews: 40, days_studied: 4, days_elapsed: 11, daily_average: 10, studied_share: 4 / 11 },
  longest_streak: 31, current_streak: 1, today_reviews: 0, today_ms: 0, ...over,
});

describe('heatmap layout', () => {
  it('puts days in Monday-first week columns', () => {
    // 1 Jan 2026 is a Thursday.
    expect(cellAt(3, 0)).toEqual({ col: 0, row: 3 });
    expect(cellAt(3, 4)).toEqual({ col: 1, row: 0 }); // Mon 5 Jan
    expect(weekCount(3, 365)).toBe(53);
    expect(weekCount(0, 364)).toBe(52);
  });

  it('labels each month at the week of its first day', () => {
    const m = monthLabels('2026-01-01', 3, 365);
    expect(m).toHaveLength(12);
    expect(m[0]).toEqual({ col: 0, label: 'Jan' });
    expect(m[1]).toEqual({ col: cellAt(3, 31).col, label: 'Feb' });
    expect(dateAt('2024-01-01', 59).toISOString().slice(0, 10)).toBe('2024-02-29');
  });

  it('shades by quartile of studied days', () => {
    expect(levels([0, 0])).toEqual([0, 0]);
    expect(levels([0, 1, 2, 3, 4, 100])).toEqual([0, 1, 1, 2, 3, 4]);
    expect(levels([5, 5, 5])).toEqual([1, 1, 1]);
  });
});

describe('heatmap words', () => {
  it("describes today's study", () => {
    expect(todayLine(0, 0)).toBe('Nothing studied yet today');
    expect(todayLine(107, 1_314_000)).toBe('Studied 107 cards in 22 minutes today · 12.3 s per card');
    expect(todayLine(1, 30_000)).toBe('Studied 1 card in 30 seconds today · 30.0 s per card');
    expect(todayLine(12, 300_000)).toBe('Studied 12 cards in 5.0 minutes today · 25.0 s per card');
  });

  it('captions a day', () => {
    const c = cal({ days: Object.assign(Array(365).fill(0), { 341: 42, 340: 1 }) });
    expect(dayCaption(c, 341)).toBe('Tue 8 Dec 2026 · 42 reviews (today)');
    expect(dayCaption(c, 340)).toBe('Mon 7 Dec 2026 · 1 review');
    expect(dayCaption(c, 0)).toBe('Thu 1 Jan 2026 · no reviews');
    expect(dayCaption(c, 364)).toBe('Thu 31 Dec 2026 · still to come');
  });

  it('nudges to keep a streak not yet extended today', () => {
    const f = statFigures(cal());
    expect(f.map((s) => s.value)).toEqual(['10 cards', '36%', '31 days', '1 day']);
    expect(f[3].hint).toBe('study today to keep it');
    expect(statFigures(cal({ today_reviews: 3 }))[3].hint).toBe('up to today');
  });
});

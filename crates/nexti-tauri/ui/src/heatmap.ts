// Pure helpers for the review heatmap (components/Heatmap.tsx): where each
// day sits in the week grid, how dark it is, and the words around it.
import type { ReviewCalendar } from './types';

const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
const WEEKDAYS = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];

/** Grid position of day `i` of the year: weeks are columns, Monday first. */
export function cellAt(startWeekday: number, i: number): { col: number; row: number } {
  const k = startWeekday + i;
  return { col: Math.floor(k / 7), row: k % 7 };
}

export function weekCount(startWeekday: number, days: number): number {
  return cellAt(startWeekday, days - 1).col + 1;
}

/** Date of day `i` of the year (`start` is YYYY-MM-DD, 1 January). */
export function dateAt(start: string, i: number): Date {
  const [y, m, d] = start.split('-').map(Number);
  return new Date(Date.UTC(y, m - 1, d + i));
}

/** Column where each month's label goes: the week holding its 1st. */
export function monthLabels(start: string, startWeekday: number, days: number): { col: number; label: string }[] {
  const out: { col: number; label: string }[] = [];
  for (let i = 0; i < days; i++) {
    const d = dateAt(start, i);
    if (d.getUTCDate() === 1) out.push({ col: cellAt(startWeekday, i).col, label: MONTHS[d.getUTCMonth()] });
  }
  return out;
}

/**
 * Shade 0 (none) to 4 for each count, split at the quartiles of the year's
 * studied days, so a light reviewer's busy day still shows dark.
 */
export function levels(days: number[]): number[] {
  const studied = days.filter((n) => n > 0).sort((a, b) => a - b);
  if (!studied.length) return days.map(() => 0);
  const q = (p: number) => studied[Math.min(studied.length - 1, Math.floor(p * studied.length))];
  const [q1, q2, q3] = [q(0.25), q(0.5), q(0.75)];
  return days.map((n) => (n <= 0 ? 0 : n <= q1 ? 1 : n <= q2 ? 2 : n <= q3 ? 3 : 4));
}

const plural = (n: number, one: string, many = one + 's') => `${n.toLocaleString()} ${n === 1 ? one : many}`;

/** "Studied 107 cards in 22 minutes today · 12.3 s per card". */
export function todayLine(reviews: number, ms: number): string {
  if (!reviews) return 'Nothing studied yet today';
  const mins = ms / 60000;
  const time = mins < 1 ? plural(Math.round(ms / 1000), 'second') : mins < 10
    ? `${mins.toFixed(1)} minutes` : plural(Math.round(mins), 'minute');
  return `Studied ${plural(reviews, 'card')} in ${time} today · ${(ms / 1000 / reviews).toFixed(1)} s per card`;
}

/** "Tue 8 Dec 2026 · 42 reviews" for the caption under the grid. */
export function dayCaption(cal: ReviewCalendar, i: number): string {
  const d = dateAt(cal.start, i);
  const when = `${WEEKDAYS[(d.getUTCDay() + 6) % 7]} ${d.getUTCDate()} ${MONTHS[d.getUTCMonth()]} ${d.getUTCFullYear()}`;
  const future = cal.today !== null && i > cal.today;
  const n = cal.days[i] ?? 0;
  return `${when} · ${future ? 'still to come' : n ? plural(n, 'review') : 'no reviews'}${i === cal.today ? ' (today)' : ''}`;
}

export function statFigures(cal: ReviewCalendar): { label: string; value: string; hint: string }[] {
  const s = cal.year_stats;
  return [
    { label: 'Daily average', value: plural(Math.round(s.daily_average), 'card'), hint: `on days you studied in ${cal.year}` },
    { label: 'Days studied', value: `${Math.round(s.studied_share * 100)}%`, hint: `${s.days_studied} of ${s.days_elapsed} days in ${cal.year}` },
    { label: 'Longest streak', value: plural(cal.longest_streak, 'day'), hint: 'all time' },
    { label: 'Current streak', value: plural(cal.current_streak, 'day'), hint: cal.today_reviews || !cal.current_streak ? 'up to today' : 'study today to keep it' },
  ];
}

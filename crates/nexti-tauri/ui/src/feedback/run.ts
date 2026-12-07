// The run ladder: how a rating moves you up or down the scale. Pure, so it is
// easy to test. It only shapes sound and the dots in the header; it never
// touches scheduling.
import { LADDER } from './sound';

export interface Run { rung: number; best: number; streak: number }

export const RUN_START: Run = { rung: 0, best: 0, streak: 0 };

/** The run after a rating, and whether it just reached the top (ten in a row). */
export function step(run: Run, rating: number): { run: Run; peak: boolean } {
  if (rating === 1) return { run: { ...run, rung: 0, streak: 0 }, peak: false };
  if (rating === 2) return { run, peak: false };
  const streak = run.streak + 1;
  const best = Math.max(run.best, streak);
  const rung = run.rung + 1;
  if (rung >= LADDER.length) return { run: { rung: 0, best, streak }, peak: true };
  return { run: { rung, best, streak }, peak: false };
}

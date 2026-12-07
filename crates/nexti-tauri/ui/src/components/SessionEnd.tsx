// The end-of-session screen: a ring that fills once, then what the session
// did. Every figure comes from nexti-core's session summary (FSRS stability
// in the review log), so it rewards memory, not volume.
import { backToDecks } from '../actions/study';
import { reducedMotion } from '../feedback/prefs';
import type { SessionSummary } from '../types';
import { Kbd } from './common';

const DAYS = ['M', 'T', 'W', 'T', 'F', 'S', 'S'];
const WEEK_GOAL = 5;

/** Days as the rating buttons show intervals: 12d, 1.4mo, 2.1y. */
export function days(d: number): string {
  if (d < 1) return `${Math.max(1, Math.round(d * 24 * 60))}m`;
  if (d < 30) return `${Math.round(d)}d`;
  if (d < 365) return `${(d / 30).toFixed(1)}mo`;
  return `${(d / 365).toFixed(1)}y`;
}

const plural = (n: number, one: string, many = one + 's') => `${n} ${n === 1 ? one : many}`;

export function SessionEnd({ summary: s, run }: { summary: SessionSummary; run: number | null }) {
  const calm = reducedMotion();
  const mins = Math.max(1, Math.round(s.minutes));
  const top = Math.max(60, ...s.grown.map((g) => g.after));
  const studied = s.week.filter(Boolean).length;
  return (
    <div className="session-end">
      <div className={'ring' + (calm ? ' calm' : '')}>
        <svg viewBox="0 0 132 132" aria-hidden="true">
          <circle cx="66" cy="66" r="58" className="track" />
          <circle cx="66" cy="66" r="58" className="fill" />
        </svg>
        <div className="num">{s.reviews}<small>{s.reviews === 1 ? 'answer' : 'answers'}</small></div>
      </div>
      <h2>That's everything due today</h2>
      <p>
        About {plural(mins, 'minute')}.{' '}
        {s.again ? `${plural(s.again, 'card')} came back for a second look, which is how they stick.` : 'Every card stuck first time.'}
      </p>
      <div className="facts">
        <div><b>{s.month_crossed}</b><span>{s.month_crossed === 1 ? 'card now lasts' : 'cards now last'} over a month</span></div>
        <div><b>{plural(s.due_tomorrow, 'card')}</b><span>due tomorrow</span></div>
        {run !== null ? <div><b>{run} in a row</b><span>your longest run</span></div> : null}
      </div>
      {s.grown.length ? <div className="grown">
        <h3>Grew the most</h3>
        {s.grown.map((g) => (
          <div className="g" key={g.card}>
            <span className="t">{g.label || 'Card'}</span>
            <span className="track"><i style={{ width: `${(100 * g.after) / top}%` }} /><i style={{ width: `${(100 * (g.before ?? 0)) / top}%` }} /></span>
            <span className="v">{g.before === null ? (g.first ? 'new' : '') : days(g.before)} → {days(g.after)}</span>
          </div>
        ))}
      </div> : null}
      <div className="week">
        <div className="days">
          {DAYS.map((d, i) => <span key={i} className={'wd' + (i === s.today ? ' now' : s.week[i] ? ' on' : '')}>{d}</span>)}
        </div>
        <span>{studied} of {WEEK_GOAL} days this week</span>
      </div>
      <button className="btn" onClick={backToDecks}>Back to decks<Kbd k="Esc" /></button>
    </div>
  );
}

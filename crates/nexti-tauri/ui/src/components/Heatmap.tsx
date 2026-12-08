// The review heatmap under the deck list: one square per day of a year,
// darker for more answers, with today's study time, streaks and a year
// picker. Self-contained: it fetches its own data (review_calendar) and
// sizes itself from its own width, scrolling sideways when narrow.
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { cellAt, dayCaption, levels, monthLabels, statFigures, todayLine, weekCount } from '../heatmap';
import { useStore } from '../store';
import { call } from '../tauri';
import type { ReviewCalendar } from '../types';
import { ChevronLeft, ChevronRight } from './common';

const ROW_LABELS = ['Mon', '', 'Wed', '', 'Fri', '', ''];

export function Heatmap() {
  const version = useStore((s) => s.dataVersion);
  const [year, setYear] = useState<number | null>(null);
  const [cal, setCal] = useState<ReviewCalendar | null>(null);
  const [hover, setHover] = useState<number | null>(null);
  const scroller = useRef<HTMLDivElement>(null);

  useEffect(() => {
    let live = true;
    call<ReviewCalendar>('review_calendar', { year }).then((c) => live && setCal(c)).catch(() => {});
    return () => { live = false; };
  }, [year, version]);

  // Narrow panes show the end of the year that matters (today, or December
  // for past years) and stay pinned there as the pane resizes, until the
  // reader scrolls back.
  const pinned = useRef(true);
  useLayoutEffect(() => {
    const el = scroller.current;
    if (!el) return;
    pinned.current = true;
    el.scrollLeft = el.scrollWidth;
    const onScroll = () => { pinned.current = el.scrollLeft + el.clientWidth >= el.scrollWidth - 2; };
    const ro = new ResizeObserver(() => { if (pinned.current) el.scrollLeft = el.scrollWidth; });
    el.addEventListener('scroll', onScroll);
    ro.observe(el);
    return () => { el.removeEventListener('scroll', onScroll); ro.disconnect(); };
  }, [cal?.year]);

  const shade = useMemo(() => (cal ? levels(cal.days) : []), [cal]);
  if (!cal) return null;

  const weeks = weekCount(cal.start_weekday, cal.days.length);
  const go = (y: number) => { setHover(null); setYear(y); };
  return (
    <section className="heatmap" aria-label="Review heatmap">
      <div className="hm-head">
        <div className="hm-today">{todayLine(cal.today_reviews, cal.today_ms)}</div>
        <div className="hm-years">
          <button className="hm-step" aria-label="Previous year" disabled={cal.year <= cal.first_year}
            onClick={() => go(cal.year - 1)}><ChevronLeft /></button>
          <span className="hm-year">{cal.year}</span>
          <button className="hm-step" aria-label="Next year" disabled={cal.year >= cal.this_year}
            onClick={() => go(cal.year + 1)}><ChevronRight /></button>
        </div>
      </div>
      <div className="hm-body">
        <div className="hm-rows" aria-hidden>
          {ROW_LABELS.map((l, i) => <span key={i} style={{ gridRow: i + 2 }}>{l}</span>)}
        </div>
        <div className="hm-scroll" ref={scroller}>
          <div className="hm-grid" style={{ ['--weeks' as string]: weeks }} onMouseLeave={() => setHover(null)}>
            {monthLabels(cal.start, cal.start_weekday, cal.days.length).map((m) => (
              <span key={m.label} className="hm-month" style={{ gridColumn: `${m.col + 1} / span 3` }}>{m.label}</span>
            ))}
            {cal.days.map((n, i) => {
              const { col, row } = cellAt(cal.start_weekday, i);
              const future = cal.today !== null && i > cal.today;
              return (
                <span key={i}
                  className={`hm-day l${shade[i]}${future ? ' is-future' : ''}${i === cal.today ? ' is-today' : ''}`}
                  style={{ gridColumn: col + 1, gridRow: row + 2 }}
                  title={dayCaption(cal, i)}
                  data-n={n}
                  onMouseEnter={() => setHover(i)} />
              );
            })}
          </div>
        </div>
      </div>
      <div className="hm-foot">
        <span className="hm-caption">{hover !== null ? dayCaption(cal, hover) : `${cal.year_stats.reviews.toLocaleString()} reviews in ${cal.year}`}</span>
        <span className="hm-legend" aria-hidden>
          Less{[0, 1, 2, 3, 4].map((l) => <span key={l} className={`hm-day l${l}`} />)}More
        </span>
      </div>
      <div className="hm-stats">
        {statFigures(cal).map((s) => (
          <div key={s.label} className="hm-stat" title={s.hint}>
            <span className="label">{s.label}</span>
            <b>{s.value}</b>
            <span className="hint">{s.hint}</span>
          </div>
        ))}
      </div>
    </section>
  );
}

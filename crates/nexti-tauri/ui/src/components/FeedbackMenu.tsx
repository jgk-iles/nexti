// The study header's "Feedback" menu: sound level, the run ladder, the
// end-of-session screen and reduced motion. Local preferences (see
// feedback/prefs.ts).
import { useEffect, useRef, useState } from 'react';
import { feedbackPrefs, setFeedbackPrefs, type FeedbackPrefs, type SoundLevel } from '../feedback/prefs';
import { preview } from '../feedback/sound';
import { getState, update } from '../store';

const LEVELS: [SoundLevel, string][] = [[0, 'Off'], [1, 'Soft'], [2, 'Full']];

export function FeedbackMenu() {
  const [open, setOpen] = useState(false);
  const [prefs, setPrefs] = useState<FeedbackPrefs>(feedbackPrefs);
  const box = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    const close = (e: MouseEvent) => { if (!box.current?.contains(e.target as Node)) setOpen(false); };
    document.addEventListener('mousedown', close);
    return () => document.removeEventListener('mousedown', close);
  }, [open]);

  const change = (patch: Partial<FeedbackPrefs>) => {
    setPrefs(setFeedbackPrefs(patch));
    if (getState().study) update('study', {}); // re-render the study screen with the new choice
  };

  const toggle = (key: 'run' | 'finish' | 'reduceMotion', label: string, hint: string) => (
    <label className="fb-row">
      <input type="checkbox" checked={prefs[key]} onChange={(e) => change({ [key]: e.target.checked })} />
      <span><b>{label}</b><small>{hint}</small></span>
    </label>
  );

  return (
    <div className="fb" ref={box}>
      <button className="ghost" aria-expanded={open} onClick={() => setOpen(!open)}
        title="Sound, run ladder and motion">{prefs.sound ? 'Sound on' : 'Sound off'}</button>
      {open ? <div className="fb-menu" role="dialog" aria-label="Study feedback">
        <div className="fb-label">Sound</div>
        <div className="fb-seg">
          {LEVELS.map(([v, l]) => (
            <button key={v} aria-pressed={prefs.sound === v}
              onClick={() => { change({ sound: v }); if (v) preview(); }}>{l}</button>
          ))}
        </div>
        {toggle('run', 'Run ladder', 'Good and Easy climb a scale, Hard holds, Again starts again. Ten in a row plays a flourish.')}
        {toggle('finish', 'Session summary', 'What grew, tomorrow\'s load and this week, when you finish a deck.')}
        {toggle('reduceMotion', 'Reduce motion', 'Fades instead of movement. On whenever your system asks for it.')}
      </div> : null}
    </div>
  );
}

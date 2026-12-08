// Study, in chromeless focus mode. Always mounted (hidden on other screens)
// so the card frame stays loaded between sessions.
import { undo } from '../actions/app';
import { audioMuted, backToDecks, hasMedia, rate, replay, reveal, setStudyFrame, setTyped, toggleMute } from '../actions/study';
import { CardFrame } from '../components/CardFrame';
import { ChevronLeft, Kbd } from '../components/common';
import { FeedbackMenu } from '../components/FeedbackMenu';
import { SessionEnd } from '../components/SessionEnd';
import { feedbackPrefs } from '../feedback/prefs';
import { LADDER } from '../feedback/sound';
import { useStore } from '../store';

export function Study() {
  const s = useStore((st) => st.study);
  useStore((st) => st.notice); // the autoplay button reads localStorage; notices follow its changes
  const c = s?.card ?? null;
  const path = s?.path ?? [];
  const left = c ? c.new + c.learning + c.review : 0;
  const answered = s?.answered ?? 0;
  const pct = answered + left ? (100 * answered) / (answered + left) : 100;
  const media = c && hasMedia(c);
  const muted = audioMuted();
  // The preselected button: the typed answer's suggestion, else Good.
  const pick = s?.suggested || 3;
  const prefs = feedbackPrefs();
  const run = s?.run;
  return <>
    <header>
      <button className="ghost" onClick={backToDecks}><ChevronLeft />Decks<Kbd k="Esc" /></button>
      <div className="crumb">
        {path.slice(0, -1).flatMap((p, i) => [p, <span key={i} className="sep"> / </span>])}
        <b>{path[path.length - 1]}</b>
      </div>
      <div className="grow" />
      {c && prefs.run && run ? <div className={'run' + (s!.peak ? ' peak' : '')} title="Correct answers in a row">
        {LADDER.map((_, i) => <i key={i} className={s!.peak || i < run.rung ? 'on' : ''} style={s!.peak ? { animationDelay: `${i * 40}ms` } : undefined} />)}
        <span className="peak-label">10 in a row</span>
      </div> : ''}
      {c ? <div className="counts"><span className="new">{c.new}</span><span className="learning">{c.learning}</span><span className="due">{c.review}</span></div> : ''}
      {media ? <button className="ghost" onClick={replay} title="Replay audio">Replay<Kbd k="R" /></button> : ''}
      {media ? <button className="ghost" onClick={toggleMute}
        title={muted ? 'Audio is muted: click to play it automatically' : 'Click to stop playing audio automatically'}>
        {muted ? 'Autoplay off' : 'Autoplay on'}
      </button> : ''}
      <FeedbackMenu />
      <button className="ghost" onClick={undo}>Undo<Kbd k="U" /></button>
    </header>
    <div className="progress"><div style={{ width: `${pct}%` }} /></div>
    <div className="stage">
      {/* Hidden rather than removed, so the iframe stays loaded. */}
      <div className={'card-frame' + (s?.motion ? ' ' + s.motion : '')} style={{ display: c ? '' : 'none' }}>
        <CardFrame title="Card" message={s?.message ?? null} onWindow={setStudyFrame} onTyped={setTyped} />
      </div>
      <div className="finished" style={{ display: c ? 'none' : '' }}>
        {!c && s && s.summary ? <SessionEnd summary={s.summary} run={prefs.run ? s.run.best : null} /> : null}
        {!c && s && !s.summary ? <>
          <h2>Done for now</h2>
          <div>{answered ? `You reviewed ${answered} card${answered === 1 ? '' : 's'} in this deck.` : 'Nothing is due in this deck.'}</div>
          <button className="btn" onClick={backToDecks}>Back to decks<Kbd k="Esc" /></button>
        </> : null}
      </div>
    </div>
    <footer>
      {c ? (s!.shown
        ? <div className="rates">
          {c.buttons.map((b) => (
            <button key={b.rating} className={'rate r' + b.rating + (b.rating === pick ? ' pick' : '') + (b.rating === pick && s!.verdict ? ' nudge' : '')} onClick={() => rate(b.rating)}>
              <span className="iv">{b.interval}</span><span className="lbl">{b.label}</span>
              <Kbd k={b.rating === pick ? `${b.rating} · Space` : String(b.rating)} />
            </button>
          ))}
        </div>
        : <button className="btn reveal" onClick={reveal}>Show answer<Kbd k="Space" /></button>) : null}
    </footer>
  </>;
}

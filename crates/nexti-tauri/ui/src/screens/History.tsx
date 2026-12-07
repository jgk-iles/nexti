// History: everything you, your agents and your tokens changed, most of
// which can be undone.
import { undoChange } from '../actions/app';
import { setState, useStore } from '../store';
import { when } from '../util';

export function History() {
  const history = useStore((s) => s.history);
  const pos = useStore((s) => s.historyPos);
  const toolbar = <div className="toolbar"><div className="title">History</div></div>;
  if (!history.length) {
    return <>
      {toolbar}
      <div className="empty">
        <h2>No changes yet</h2>
        <div>Everything you, your agents and your tokens change shows up here, and most of it can be undone.</div>
      </div>
    </>;
  }
  return <>
    {toolbar}
    <div className="history">
      {history.map((e, i) => (
        <div key={e.id} className={`hrow ${e.status}${i === pos ? ' sel' : ''}`} onClick={() => setState({ historyPos: i })}>
          <div className="when">{when(e.at)}</div>
          <div className="who">{e.actor}</div>
          <div className="what" title={e.summary}>{e.summary}</div>
          <div className="status">{e.status}</div>
          {e.undoable
            ? <button className="btn" onClick={(ev) => { ev.stopPropagation(); undoChange(e.id); }}>Undo</button>
            : <div />}
        </div>
      ))}
    </div>
  </>;
}

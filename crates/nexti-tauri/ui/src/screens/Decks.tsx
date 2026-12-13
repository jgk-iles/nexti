// The deck list: today's summary and the deck tree, which scrolls and folds
// (trees start folded; arrows or Left/Right fold).
import { exportPackage, importPackage } from '../actions/app';
import { hasChildren, selectDeck, studyTarget, toggleFold, visibleDecks } from '../actions/decks';
import { reviewItems } from '../actions/proposals';
import { openDeck } from '../actions/study';
import { ChevronDown, ChevronRight, Kbd } from '../components/common';
import { Heatmap } from '../components/Heatmap';
import { useStore } from '../store';
import { shortName, total } from '../util';

const Num = ({ n, cls }: { n: number; cls: string }) => <span className={'n ' + (n ? cls : 'zero')}>{n}</span>;

export function Decks() {
  const decks = useStore((s) => s.decks);
  const collapsed = useStore((s) => s.collapsed);
  const selected = useStore((s) => s.selected);
  const pending = useStore((s) => reviewItems(s.proposals).length);

  const toolbar = (
    <div className="toolbar">
      <div className="title">Decks</div>
      <div className="grow" />
      <button className="btn" onClick={exportPackage}>Export<Kbd k="E" /></button>
      <button className="btn" onClick={importPackage}>Import<Kbd k="I" /></button>
    </div>
  );
  if (!decks.length) {
    return <>
      {toolbar}
      <div className="empty">
        <h2>No decks yet</h2>
        <div>Import an Anki package (.apkg) to start, or pair with an agent and ask it for cards.</div>
        <button className="btn primary" onClick={importPackage}>Import a deck<Kbd k="I" /></button>
      </div>
    </>;
  }
  const sum = decks.filter((d) => d.depth === 0).reduce(
    (a, d) => ({ new: a.new + d.counts.new, learning: a.learning + d.counts.learning, review: a.review + d.counts.review }),
    { new: 0, learning: 0, review: 0 },
  );
  const due = total(sum);
  const target = studyTarget(decks, collapsed, selected);
  const minutes = Math.max(1, Math.round((sum.review * 8 + sum.learning * 10 + sum.new * 20) / 60));
  return <>
    {toolbar}
    <section className="today">
      <div className="lede">
        <div className="label">Today</div>
        <div className="big">{due
          ? <><span className="nb">{`${due} card${due === 1 ? '' : 's'}`}</span> · <span className="nb">{`about ${minutes} min`}</span></>
          : 'All done for today'}</div>
        <div className="sub">{pending
          ? `${pending} proposed change${pending === 1 ? '' : 's'} waiting for review`
          : 'No agent proposals waiting'}</div>
      </div>
      <div className="stats">
        <div className="stat"><b style={{ color: 'var(--new)' }}>{sum.new}</b>new</div>
        <div className="stat"><b style={{ color: 'var(--learning)' }}>{sum.learning}</b>learning</div>
        <div className="stat"><b style={{ color: 'var(--due)' }}>{sum.review}</b>due</div>
      </div>
      <button className="btn primary" disabled={!due || !target} onClick={() => target && openDeck(target.id)}>
        {due && target ? `Study ${shortName(target.name)}` : 'Study'}<Kbd k="Enter" />
      </button>
    </section>
    <section className="decks">
      <div className="row head">
        <span>Deck</span><span className="n">New</span><span className="n">Learn</span><span className="n">Due</span><span />
      </div>
      {visibleDecks(decks, collapsed).map((i) => {
        const d = decks[i];
        const parent = hasChildren(decks, i);
        const folded = collapsed.has(d.id);
        const done = total(d.counts) === 0;
        return (
          <div key={d.id} className={'row deck' + (i === selected ? ' sel' : '')}
            onClick={() => selectDeck(i)} onDoubleClick={() => openDeck(d.id)}>
            <span className="name" style={{ paddingLeft: `${d.depth * 28}px` }}>
              {parent
                ? <button className="fold" aria-label={folded ? 'Show subdecks' : 'Hide subdecks'}
                  onClick={(e) => { e.stopPropagation(); toggleFold(d.id); }}>
                  {folded ? <ChevronRight /> : <ChevronDown />}
                </button>
                : <span className="fold-spacer" />}
              <span className={'text' + (parent ? ' parent' : '') + (done ? ' done' : '')}>{shortName(d.name)}</span>
            </span>
            <Num n={d.counts.new} cls="new" /><Num n={d.counts.learning} cls="learning" /><Num n={d.counts.review} cls="due" />
            <span className="go">Study<Kbd k="Enter" /></span>
          </div>
        );
      })}
    </section>
    <Heatmap />
  </>;
}

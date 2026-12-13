// Proposals: each proposal lists every change in it (one per card or
// edit). The selected change is shown in full beside the list: its card
// rendered in a sandboxed iframe, then every field, with the old value
// struck through for edits. Each change, each proposal, or everything can
// be accepted or rejected.
import { useLayoutEffect, useMemo, useRef } from 'react';
import {
  clampPos, decide, decideItem, flipReview, headline, kindLabel, reviewItems, selectReview, setAutoMode, toggleProposalFold,
} from '../actions/proposals';
import { CardFrame } from '../components/CardFrame';
import { ChevronDown, ChevronLeft, ChevronRight, Kbd } from '../components/common';
import { showDetail } from '../actions/layout';
import { useStore, type CardMessage } from '../store';
import type { Proposal, ProposalItem } from '../types';
import { cardVars, isDark, plainText, plural } from '../util';

function ItemButtons({ p, item, labels = false }: { p: Proposal; item: ProposalItem; labels?: boolean }) {
  return (
    <div className="decide">
      <button className={labels ? 'btn' : 'icon-btn reject'} title="Reject this change"
        onClick={(e) => { e.stopPropagation(); decideItem(p.id, item.index, false); }}>
        {labels ? <>Reject<Kbd k="X" /></> : '✕'}
      </button>
      <button className={labels ? 'btn primary' : 'icon-btn accept'} title="Accept this change"
        onClick={(e) => { e.stopPropagation(); decideItem(p.id, item.index, true); }}>
        {labels ? <>Accept<Kbd k="Enter" /></> : '✓'}
      </button>
    </div>
  );
}

function FieldRows({ item }: { item: ProposalItem }) {
  return <>
    {item.fields.filter((f) => f.value.trim() || f.old != null).map((f) => (
      <div key={f.name} className="field">
        <div className="name">{f.name}</div>
        <div className="value">
          {f.old != null ? <div className="old">{plainText(f.old) || '(empty)'}</div> : null}
          <div className={f.old != null ? 'new' : ''}>{plainText(f.value) || '(empty)'}</div>
        </div>
      </div>
    ))}
    {item.tags.length || item.old_tags ? (
      <div className="field">
        <div className="name">Tags</div>
        <div className="value">
          {item.old_tags ? <div className="old">{item.old_tags.join(' ') || '(none)'}</div> : null}
          <div className={item.old_tags ? 'new tags' : 'tags'}>{item.tags.join(' ') || '(none)'}</div>
        </div>
      </div>
    ) : null}
  </>;
}

export function Proposals() {
  const proposals = useStore((s) => s.proposals);
  const reviewPos = useStore((s) => s.reviewPos);
  const back = useStore((s) => s.reviewBack);
  const folded = useStore((s) => s.foldedProposals);
  const themeTick = useStore((s) => s.themeTick);
  const listRef = useRef<HTMLDivElement>(null);
  const scrollTop = useRef(0);

  const all = reviewItems(proposals);
  const waiting = all.length;
  const pos = clampPos(reviewPos, waiting);
  const selected = all[pos];
  const preview = selected?.item.preview ?? null;

  const message = useMemo<CardMessage | null>(() => preview && {
    type: 'show', css: preview.css, html: back ? preview.answer : preview.question, ord: 0,
    nexti: preview.nexti_style, dark: isDark(), vars: cardVars(),
  }, [preview, back, themeTick]);

  // Keep the list's scroll position when it is rebuilt.
  useLayoutEffect(() => { if (listRef.current) listRef.current.scrollTop = scrollTop.current; });

  const toolbar = (
    <div className="toolbar">
      <div className="heading">
        <div className="title">Proposals</div>
        <div className="sub">{waiting
          ? `${plural(waiting, 'change')} waiting. Nothing changes until you accept.`
          : 'Changes your agents suggest wait here for your OK.'}</div>
      </div>
      <div className="grow" />
      {waiting ? <button className="btn" onClick={() => decide(null, false)}>Reject all</button> : null}
      {waiting ? <button className="btn primary" onClick={() => decide(null, true)}>{`Accept all ${waiting}`}<Kbd k="A" /></button> : null}
    </div>
  );
  if (!waiting) {
    return <>
      {toolbar}
      <div className="empty">
        <h2>Nothing to review</h2>
        <div>When an agent proposes cards or edits, they wait here until you accept them.</div>
      </div>
    </>;
  }

  let flat = 0;
  const { p, item } = selected;
  const cards = item.cards > 1 ? ` · ${plural(item.cards, 'card')}, first shown` : '';
  return <>
    {toolbar}
    <div className="review">
      <div className="proposals" ref={listRef} onScroll={(e) => { scrollTop.current = e.currentTarget.scrollTop; }}>
        {proposals.map((pr) => {
          const isFolded = folded.has(pr.id);
          const rows = pr.items.map((it) => {
            const at = flat++;
            return (
              <div key={it.index} className={'item' + (at === pos ? ' sel' : '')} onClick={() => { selectReview(at); showDetail(true); }}>
                <span className={'badge kind ' + it.kind}>{kindLabel(it)}</span>
                <div className="what">
                  <div className="line">{headline(it)}</div>
                  {it.deck ? <div className="deck">{it.deck.split('::').join(' / ')}</div> : null}
                </div>
                <ItemButtons p={pr} item={it} />
              </div>
            );
          });
          return (
            <article key={pr.id} className={'proposal' + (isFolded ? ' folded' : '')}>
              <div className="meta">
                <button className="fold" title={isFolded ? 'Show changes' : 'Hide changes'} onClick={() => toggleProposalFold(pr.id)}>
                  {isFolded ? <ChevronRight /> : <ChevronDown />}
                </button>
                <span className="avatar">{(pr.who[0] || '?').toUpperCase()}</span>
                <b>{pr.who}</b>
                <span>{`${plural(pr.items.length, 'change')} · ${pr.when}`}</span>
                <div className="grow" />
                <button className="btn" onClick={() => decide(pr.id, false)}>Reject all</button>
                <button className="btn primary" onClick={() => decide(pr.id, true)}>Accept all</button>
              </div>
              <label className="auto-toggle" title="Everything still shows in History and can be undone.">
                <input type="checkbox" checked={pr.auto} onChange={(e) => setAutoMode(pr.actor, pr.who, e.target.checked)} />
                {`Apply ${pr.who}'s future changes without review`}
              </label>
              {isFolded ? null : <div className="items">{rows}</div>}
            </article>
          );
        })}
      </div>
      <aside className="detail">
        <button className="ghost back" onClick={() => showDetail(false)}><ChevronLeft />All changes</button>
        <div className="detail-head">
          <div>
            <div className="kind-line">{kindLabel(item) + cards}</div>
            {item.deck ? <div className="deck">{item.deck.split('::').join(' / ') + (item.note_type ? ` · ${item.note_type}` : '')}</div> : null}
          </div>
          <div className="grow" />
          <ItemButtons p={p} item={item} labels />
        </div>
        {/* Kept mounted (hidden) when a change has no card, so the frame stays loaded. */}
        <div className="preview" hidden={!preview}>
          <div className="card-frame"><CardFrame title="Card preview" message={message} /></div>
          <div className="sides">
            <button className={back ? '' : 'on'} onClick={() => flipReview(false)}>Front</button>
            <button className={back ? 'on' : ''} onClick={() => flipReview(true)}>Back</button>
            <span className="hint"><Kbd k="Space" /> flip</span>
          </div>
        </div>
        <div className="fields">{item.fields.length || item.tags.length ? <FieldRows item={item} /> : <div>{item.summary}</div>}</div>
      </aside>
    </div>
  </>;
}

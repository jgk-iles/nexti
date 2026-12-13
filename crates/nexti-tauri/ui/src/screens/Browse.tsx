// Browse: search every card, see them in a table, and act on many at once.
import { useEffect, useRef, useState, type KeyboardEvent } from 'react';
import {
  clickRow, dueText, editFocused, moveCardsPrompt, moveFocus, search, setSort, tagsPrompt, toggleSuspend,
} from '../actions/browse';
import { ChevronLeft, Kbd } from '../components/common';
import { showDetail } from '../actions/layout';
import { setState, useStore, type Prompt } from '../store';
import type { BrowseRow } from '../types';

const COLUMNS: { key: string; label: string; cls: string; fmt?: (r: BrowseRow) => string }[] = [
  { key: 'sort_field', label: 'Sort field', cls: 'c-sort' },
  { key: 'card_name', label: 'Card', cls: 'c-card' },
  { key: 'deck', label: 'Deck', cls: 'c-deck' },
  { key: 'due', label: 'Due', cls: 'c-due', fmt: (r) => dueText(r) },
  { key: 'interval_days', label: 'Interval', cls: 'c-num', fmt: (r) => (r.state === 'new' ? '' : `${r.interval_days}d`) },
  { key: 'difficulty', label: 'Difficulty', cls: 'c-num', fmt: (r) => (r.difficulty == null ? '' : r.difficulty.toFixed(1)) },
  { key: 'tags', label: 'Tags', cls: 'c-tags', fmt: (r) => r.tags.join(' ') },
];

/** The bar that asks for a deck or tags before moving or tagging. */
function PromptBar({ prompt }: { prompt: Prompt }) {
  const decks = useStore((s) => s.decks);
  const [value, setValue] = useState('');
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => { input.current?.focus(); }, []);
  const done = (ok: boolean) => {
    setState({ prompt: null });
    if (ok && value.trim()) prompt.onDone(value.trim());
  };
  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === 'Enter') { e.preventDefault(); done(true); }
    if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); e.nativeEvent.stopImmediatePropagation(); done(false); }
  };
  return (
    <div id="browse-prompt" className="bprompt">
      <span>{prompt.label}</span>
      <input ref={input} type="text" placeholder={prompt.placeholder} list={prompt.decks ? 'browse-decks' : undefined}
        value={value} onChange={(e) => setValue(e.target.value)} onKeyDown={onKeyDown} />
      {prompt.decks ? <datalist id="browse-decks">{decks.map((d) => <option key={d.id} value={d.name} />)}</datalist> : null}
      <button className="btn primary" onClick={() => done(true)}>OK</button>
      <button className="btn" onClick={() => done(false)}>Cancel</button>
    </div>
  );
}

function SearchBox() {
  const query = useStore((s) => s.browse.query);
  const [value, setValue] = useState(query);
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  return (
    <input className="bsearch" type="search" placeholder={'Search: deck:Spanish tag:verb is:due "exact phrase"'} value={value}
      onChange={(e) => {
        const v = e.target.value;
        setValue(v);
        clearTimeout(timer.current);
        timer.current = setTimeout(() => search(v), 200);
      }}
      onKeyDown={(e) => {
        if (e.key === 'ArrowDown' || e.key === 'Enter') { e.preventDefault(); e.currentTarget.blur(); moveFocus(1); }
      }} />
  );
}

export function Browse() {
  const b = useStore((s) => s.browse);
  const prompt = useStore((s) => s.prompt);
  const n = b.sel.size || (b.focus >= 0 ? 1 : 0);
  const status = b.error
    ? <span className="berror">{b.error}</span>
    : <span className="muted">{`${b.total} card${b.total === 1 ? '' : 's'}${b.total > b.rows.length ? `, showing ${b.rows.length}` : ''}${n ? ` · ${n} selected` : ''}`}</span>;
  return <>
    <div className="toolbar">
      <div className="title">Browse</div>
      <div className="bactions">
        <button className="btn" disabled={b.focus < 0 && !n} onClick={editFocused}>Edit <Kbd k="E" /></button>
        <button className="btn" disabled={!n} onClick={toggleSuspend}>Suspend <Kbd k="S" /></button>
        <button className="btn" disabled={!n} onClick={moveCardsPrompt}>Move <Kbd k="M" /></button>
        <button className="btn" disabled={!n} onClick={() => tagsPrompt(false)}>Add tags <Kbd k="T" /></button>
        <button className="btn" disabled={!n} onClick={() => tagsPrompt(true)}>Remove tags</button>
      </div>
    </div>
    <div className="bbar"><SearchBox />{status}</div>
    {prompt ? <PromptBar key={prompt.label} prompt={prompt} /> : <div id="browse-prompt" className="bprompt" hidden />}
    <div className="bbody">
      <div className="btable">
        <div className="brow bhead">
          {COLUMNS.map((c) => {
            const on = b.sort?.key === c.key;
            return (
              <div key={c.key} className={c.cls + (on ? ' sorted' : '')} onClick={() => setSort(c.key)}>
                {c.label}{on ? (b.sort!.dir === 1 ? ' ↑' : ' ↓') : ''}
              </div>
            );
          })}
        </div>
        <div className="brows">
          {b.rows.map((r, i) => (
            <div key={r.card}
              className={'brow' + (b.sel.has(r.card) ? ' sel' : '') + (i === b.focus ? ' focus' : '') +
                (r.queue === 'suspended' ? ' suspended' : '') + (r.queue.startsWith('buried') ? ' buried' : '')}
              onClick={(e) => { clickRow(i, e); if (!e.shiftKey && !e.ctrlKey && !e.metaKey) showDetail(true); }} onDoubleClick={editFocused}>
              {COLUMNS.map((c) => (
                <div key={c.key} className={c.cls} title={c.key === 'sort_field' ? r.sort_field : undefined}>
                  {c.fmt ? c.fmt(r) : String(r[c.key] ?? '')}
                </div>
              ))}
            </div>
          ))}
        </div>
      </div>
      {b.note
        ? <div className="bnote">
          <div className="bnote-head">
            <button className="ghost back" onClick={() => showDetail(false)}><ChevronLeft />Cards</button>
            <div className="muted grow">{`${b.note.note_type} · ${b.note.decks.join(', ')}`}</div>
            <button className="btn small" onClick={editFocused}>Edit</button>
          </div>
          {b.note.fields.map(([k, v]) => (
            <div key={k} className="bfield">
              <div className="muted">{k}</div>
              <div className="bvalue">{v.replace(/<[^>]*>/g, ' ').replace(/&nbsp;/g, ' ')}</div>
            </div>
          ))}
          <div className="bfield"><div className="muted">Tags</div><div>{b.note.tags.join(' ') || '—'}</div></div>
        </div>
        : <div className="bnote muted">{b.rows.length ? 'Select a card to see its note.' : 'No cards match.'}</div>}
    </div>
  </>;
}

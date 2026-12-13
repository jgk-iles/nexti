// The Add screen: write a note with live preview while your paired agent
// works on it beside you (see actions/editor.ts).
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { importPackage } from '../actions/app';
import {
  QUICK_ACTIONS, addNote, changeChoice, clearNote, flipPreview, stopEditing, pickType, registerField, registerFieldsRoot,
  registerPanelInput, registerTags, resolveField, scheduleSave, sendFromPanel, sendPreview, setFocused,
  setPanel, showPreviewCard, suggestionFor, togglePanel,
} from '../actions/editor';
import { cancelPair, startPair } from '../actions/pair';
import { CardFrame } from '../components/CardFrame';
import { ChatLog, Composer } from '../components/Chat';
import { Icon, Kbd } from '../components/common';
import { OcclusionEditor } from '../components/Occlusion';
import { cleanInto, cleaned, fieldHtml } from '../editorHtml';
import { getState, useStore } from '../store';
import type { DraftField, Suggestion } from '../types';
import { edPlainText } from '../util';

function SuggestionBox({ name, current, proposed, s }: { name: string; current: string; proposed: string | string[]; s: Suggestion }) {
  const was = edPlainText(current);
  const now = name === '#tags' ? (proposed as string[]).join(' ') : edPlainText(proposed as string);
  return (
    <div className="ed-suggest">
      <div className="ed-diff">
        {was ? <div className="ed-was">{was}</div> : null}
        <div className="ed-now">{now || '(empty)'}</div>
      </div>
      <div className="ed-suggest-bar">
        <span className="ed-reason">{s.comment ? `${s.who}: “${s.comment}”` : `Suggested by ${s.who}`}</span>
        <button className="btn small" onClick={() => resolveField(name, false)}>Dismiss<Kbd k="Esc" /></button>
        <button className="btn small primary" onClick={() => resolveField(name, true)}>Accept<Kbd k="Tab" /></button>
      </div>
    </div>
  );
}

/** The suggestion under a field, if an agent suggested something for it. */
function Slot({ field }: { field: DraftField }) {
  const view = useStore((s) => s.editor.view)!;
  const s = suggestionFor(view, field.name);
  return <div className="ed-slot">{s ? <SuggestionBox name={field.name} current={field.value} proposed={s.fields[field.name]} s={s} /> : ''}</div>;
}

/** Runs `apply` on mount and whenever field editors should take the view's values. */
function useResync(name: string, apply: () => void) {
  const sync = useStore((s) => s.editor.sync);
  const mounted = useRef(false);
  useLayoutEffect(() => {
    const e = getState().editor;
    if (mounted.current && e.keepFocused && e.focused === name) return;
    mounted.current = true;
    apply();
  }, [sync]);
}

/** A field editor: contenteditable, not controlled by React. */
function FieldInput({ field }: { field: DraftField }) {
  const ref = useRef<HTMLDivElement>(null);
  const base = useStore((s) => s.base);
  useEffect(() => registerField(field.name, () => fieldHtml(ref.current!)), [field.name]);
  useResync(field.name, () => {
    const el = ref.current!;
    const value = getState().editor.view?.fields.find((f) => f.name === field.name)?.value ?? '';
    if (fieldHtml(el) !== value) cleanInto(el, value, base);
  });
  return (
    <div ref={ref} className="ed-input" contentEditable suppressContentEditableWarning spellCheck data-field={field.name}
      role="textbox" aria-multiline="true" aria-label={field.name}
      onInput={scheduleSave}
      onFocus={() => setFocused(field.name)}
      onBlur={() => setFocused(null)}
      onPaste={(e) => {
        // Paste as plain text: no foreign styles or scripts into the note.
        e.preventDefault();
        document.execCommand('insertText', false, e.clipboardData.getData('text/plain'));
      }} />
  );
}

function FieldBlock({ field }: { field: DraftField }) {
  const suggested = useStore((s) => !!(s.editor.view && suggestionFor(s.editor.view, field.name)));
  return (
    <div className={'ed-field' + (suggested ? ' suggested' : '')} data-field={field.name}>
      <div className="ed-name">{field.name}
        {field.sticky ? <span className="ed-hint">sticky</span> : null}
        {field.description ? <span className="ed-hint">{field.description}</span> : null}
      </div>
      <FieldInput field={field} />
      <Slot field={field} />
    </div>
  );
}

/** Image occlusion: the first two fields (Occlusion, Image) are edited with
 *  the mask editor; their values are kept here for saving. */
function OcclusionBlock({ occ, img }: { occ: DraftField; img: DraftField }) {
  const base = useStore((s) => s.base);
  const occValue = useRef('');
  const imgValue = useRef('');
  const [occText, setOccText] = useState('');
  const [imageSrc, setImageSrc] = useState('');
  useEffect(() => {
    const a = registerField(occ.name, () => occValue.current);
    const b = registerField(img.name, () => imgValue.current);
    return () => { a(); b(); };
  }, [occ.name, img.name]);
  // Re-read the values when they change elsewhere (added, cleared, accepted
  // suggestion); what this editor saved itself comes back unchanged.
  useResync(occ.name, () => {
    const fields = getState().editor.view?.fields ?? [];
    const o = cleaned(fields.find((f) => f.name === occ.name)?.value ?? '', base);
    const i = cleaned(fields.find((f) => f.name === img.name)?.value ?? '', base);
    if (o.html !== occValue.current) { occValue.current = o.html; setOccText(o.html); }
    if (i.html !== imgValue.current) { imgValue.current = i.html; setImageSrc(i.imageSrc); }
  });
  const suggested = useStore((s) => !!(s.editor.view && suggestionFor(s.editor.view, occ.name)));
  return <>
    <div className={'ed-field' + (suggested ? ' suggested' : '')} data-field={occ.name}>
      <div className="ed-name">Image and masks<span className="ed-hint">each mask, or group of masks, is one card</span></div>
      <div className="ed-io">
        <OcclusionEditor imageSrc={imageSrc} occlusionText={occText}
          onChange={(text) => { occValue.current = cleaned(text, base).html; scheduleSave(); }}
          onImage={(name) => {
            const i = cleaned(`<img src="${name.replaceAll('"', '&quot;')}">`, base);
            imgValue.current = i.html;
            setImageSrc(i.imageSrc);
            scheduleSave();
          }} />
      </div>
      <Slot field={occ} />
    </div>
    <div className="ed-field" data-field={img.name} hidden><Slot field={img} /></div>
  </>;
}

function TagsField() {
  const ref = useRef<HTMLInputElement>(null);
  const view = useStore((s) => s.editor.view)!;
  useEffect(() => { registerTags(() => ref.current?.value ?? ''); return () => registerTags(null); }, []);
  useResync('#tags', () => { ref.current!.value = getState().editor.view?.draft.tags.join(' ') ?? ''; });
  const ts = suggestionFor(view, '#tags');
  return (
    <div className={'ed-field' + (ts ? ' suggested' : '')}>
      <div className="ed-name">Tags</div>
      <input ref={ref} className="ed-tags" type="text" spellCheck={false} placeholder="Tags, separated by spaces"
        onInput={scheduleSave} onFocus={() => setFocused('#tags')} onBlur={() => setFocused(null)} />
      <div>{ts ? <SuggestionBox name="#tags" current={view.draft.tags.join(' ')} proposed={ts.tags!} s={ts} /> : ''}</div>
    </div>
  );
}

function Fields() {
  const view = useStore((s) => s.editor.view)!;
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => { registerFieldsRoot(ref.current); return () => registerFieldsRoot(null); }, []);
  const io = view.occlusion && view.fields.length >= 2;
  const rest = io ? view.fields.slice(2) : view.fields;
  // Keyed by note type: a new type builds new editors.
  return (
    <div className="ed-fields" ref={ref} key={view.draft.note_type}>
      {io ? <OcclusionBlock occ={view.fields[0]} img={view.fields[1]} /> : null}
      {rest.map((f) => <FieldBlock key={f.name} field={f} />)}
    </div>
  );
}

function Preview() {
  const e = useStore((s) => s.editor);
  const view = e.view!;
  return (
    <div className="ed-preview">
      <div className="ed-preview-head">
        <div className="ed-name grow">Preview</div>
        <div className="ed-tabs">
          {e.previews.map((_, i) => (
            <button key={i} className={'chip' + (i === e.card ? ' on' : '')} onClick={() => showPreviewCard(i)}>
              {view.cloze ? `c${i + 1}` : `Card ${i + 1}`}
            </button>
          ))}
          {e.previews.length ? <button className="chip" onClick={flipPreview}>{e.back ? 'Back' : 'Front'}</button> : ''}
        </div>
      </div>
      <div className="ed-card"><CardFrame title="Card preview" message={e.message} onReady={sendPreview} /></div>
      <div className="ed-note">
        {e.previews.length ? (view.suggestions.length ? 'Shows suggestions as if accepted. ' : '') : 'Fill in the fields to see the card.'}
      </div>
    </div>
  );
}

function AgentPanel() {
  const p = useStore((s) => s.pair) || { active: false, ready: false, busy: false, agent: '', entries: [], permission: null };
  const agents = useStore((s) => s.agents);
  const open = useStore((s) => s.editor.panelOpen);
  const dock = useStore((s) => s.dock);
  const ready = p.active && p.ready;
  return <>
    {/* Below the docked width the panel covers the form: a tap outside closes it. */}
    {open && !dock ? <div className="scrim ed-scrim" onClick={() => setPanel(false)} /> : null}
    <aside className={'ed-panel' + (dock ? ' docked' : ' floating')} hidden={!open} aria-label="Agent">
      <div className="handle" />
      <div className="ed-panel-head">
        <span className={'dot' + (ready ? ' on' : '')} />
        <b className="grow">{p.active ? p.agent : 'Agent'}</b>
        {p.busy ? <button className="btn small" onClick={() => cancelPair()}>Stop</button> : ''}
        <button className="icon-btn plain" aria-label="Hide agent" title="Hide agent (Ctrl J)" onClick={() => setPanel(false)}>
          <Icon>{dock ? <path d="M9 6l6 6-6 6" /> : <path d="M6 6l12 12M18 6L6 18" />}</Icon>
        </button>
      </div>
      {!p.active && !p.entries.length
        ? <div className="chat ed-chat">
          <div className="ed-intro">
            <p>Pair with your own agent and it can see this note as you write it. Its edits appear on the fields for you to accept.</p>
            {agents.map((a, i) => (
              <button key={a.name} className={i === 0 ? 'btn primary' : 'btn'} onClick={() => startPair(i)}>{`Pair with ${a.name}`}</button>
            ))}
          </div>
        </div>
        : <ChatLog pair={p} className="chat ed-chat" />}
      <div className="ed-quick">
        {(ready ? QUICK_ACTIONS : []).map(([label, prompt]) => (
          <button key={label} className="chip" disabled={p.busy} onClick={() => sendFromPanel(prompt)}>{label}</button>
        ))}
      </div>
      <Composer placeholder="Ask about this note…" disabled={!ready} sendDisabled={!ready || p.busy}
        onSend={(text) => sendFromPanel(text)} inputRef={registerPanelInput} />
    </aside>
  </>;
}

export function Add() {
  const e = useStore((s) => s.editor);
  const pair = useStore((s) => s.pair);
  const v = e.view;
  if (!v) {
    return (
      <div className="ed-main">
        <div className="empty">
          <h2>Nothing to add to yet</h2>
          <div>Import an Anki package first: its decks and note types are what new notes use.</div>
          <button className="btn primary" onClick={importPackage}>Import a deck<Kbd k="I" /></button>
        </div>
      </div>
    );
  }
  const n = v.suggestions.length;
  const status = n
    ? `${n === 1 ? v.suggestions[0].who : n + ' agents'} suggested changes`
    : (pair?.ready ? `${pair.agent} can see this note` : (v.draft.editing ? 'Saved note: changes apply when you save' : 'Draft saved'));
  const hasOcclusionType = e.choices.note_types.some((t) => t.occlusion);
  const editing = !!v.draft.editing;
  return <>
    <section className="ed-main">
      <div className="toolbar">
        <div className="title">{editing ? 'Edit note' : 'Add'}</div>
        <label className="ed-label">Type
          <select className="ed-select" aria-label="Note type" value={v.draft.note_type} disabled={editing}
            title={editing ? 'A saved note keeps its note type' : undefined} onChange={(ev) => pickType(ev.target.value)}>
            {e.choices.note_types.map((t) => <option key={t.name} value={t.name}>{t.name}</option>)}
            {hasOcclusionType ? null : <option value="#io">Image Occlusion (add)</option>}
          </select>
        </label>
        <label className="ed-label">Deck
          <select className="ed-select" aria-label="Deck" value={v.draft.deck} disabled={editing}
            title={editing ? 'Move cards to another deck from Browse (M)' : undefined} onChange={(ev) => changeChoice('deck', ev.target.value)}>
            {e.choices.decks.map((d) => <option key={d} value={d}>{d.replaceAll('::', ' / ')}</option>)}
          </select>
        </label>
        <div className="grow" />
        <span className="ed-status">{status}</span>
        <button className="ghost" onClick={togglePanel}>{e.panelOpen ? 'Hide agent' : 'Show agent'}<Kbd k="Ctrl J" /></button>
      </div>
      <div className="ed-body">
        <div className="ed-col">
          <Fields />
          <TagsField />
          <div className="ed-dup" hidden={!v.duplicates}>
            {v.duplicates ? `A ${v.draft.note_type} note with the same ${v.fields[0]?.name || 'first field'} already exists.` : ''}
          </div>
        </div>
        <Preview />
      </div>
      <div className="ed-actions">
        <span className="ed-keys"><Kbd k="Ctrl" /> <Kbd k="B" /> bold · <Kbd k="Ctrl" /> <Kbd k="Shift" /> <Kbd k="C" /> cloze · <Kbd k="Ctrl" /> <Kbd k="P" /> flip preview</span>
        <div className="grow" />
        {editing
          ? <button className="btn" onClick={stopEditing}>Cancel<Kbd k="Esc" /></button>
          : <button className="btn" onClick={clearNote}>Clear</button>}
        <button className="btn primary" disabled={!v.cards} onClick={addNote}>
          {editing ? 'Save' : (v.cards > 1 ? `Add ${v.cards} cards` : 'Add')}<Kbd k="Ctrl Enter" />
        </button>
      </div>
    </section>
    <AgentPanel />
  </>;
}

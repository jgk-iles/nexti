// Note types: rename, add, remove and reorder fields and card templates,
// edit templates and styling, and see a real note rendered as you type.
// Saving changes every note of the type at once; History can undo it.
import { useEffect, useMemo, useRef, useState } from 'react';
import {
  editFrom, freshName, getNoteType, listNoteTypes, moved, previewNoteType, saveNoteType,
} from '../actions/noteTypes';
import { refresh } from '../actions/app';
import { CardFrame } from '../components/CardFrame';
import { useStore, type CardMessage } from '../store';
import { notify } from '../tauri';
import type { NoteTypeEdit, NoteTypePreview, NoteTypeRow, NoteTypeView } from '../types';
import { cardVars, isDark } from '../util';

type Tab = 'fields' | 'cards' | 'styling';

function FieldsTab({ edit, view, set }: { edit: NoteTypeEdit; view: NoteTypeView; set: (e: NoteTypeEdit) => void }) {
  const fields = edit.fields;
  const put = (i: number, patch: Partial<NoteTypeEdit['fields'][number]>) =>
    set({ ...edit, fields: fields.map((f, j) => (j === i ? { ...f, ...patch } : f)) });
  return (
    <div className="nt-list">
      {fields.map((f, i) => (
        <div key={i} className="nt-field">
          <div className="nt-row">
            <input className="nt-input grow" aria-label="Field name" value={f.name} spellCheck={false}
              onChange={(e) => put(i, { name: e.target.value })} />
            <span className="nt-from">{f.from === null ? 'new' : f.from !== f.name ? `was ${f.from}` : ''}</span>
            <button className="btn small" aria-label="Move up" disabled={i === 0} onClick={() => set({ ...edit, fields: moved(fields, i, -1) })}>↑</button>
            <button className="btn small" aria-label="Move down" disabled={i === fields.length - 1} onClick={() => set({ ...edit, fields: moved(fields, i, 1) })}>↓</button>
            <button className="btn small" disabled={fields.length === 1}
              title={f.from !== null && view.notes ? `Removes this field's contents from ${view.notes} notes` : undefined}
              onClick={() => set({ ...edit, fields: fields.filter((_, j) => j !== i) })}>Remove</button>
          </div>
          <div className="nt-row">
            <input className="nt-input grow small" aria-label="Description" placeholder="Hint shown in the editor (optional)" value={f.description}
              onChange={(e) => put(i, { description: e.target.value })} />
            <label className="nt-check" title="Keep the value when adding the next note">
              <input type="checkbox" checked={f.sticky} onChange={(e) => put(i, { sticky: e.target.checked })} />Sticky
            </label>
          </div>
        </div>
      ))}
      <div>
        <button className="btn small" onClick={() => set({
          ...edit,
          fields: [...fields, { name: freshName('Field', fields.map((f) => f.name)), from: null, description: '', sticky: false }],
        })}>Add field</button>
      </div>
      <p className="muted nt-help">Renaming a field keeps its contents and updates the templates that use it. Removing one deletes its contents from every note of this type.</p>
    </div>
  );
}

function CardsTab({ edit, view, set, card, setCard }: {
  edit: NoteTypeEdit; view: NoteTypeView; set: (e: NoteTypeEdit) => void; card: number; setCard: (i: number) => void;
}) {
  const ts = edit.templates;
  const t = ts[Math.min(card, ts.length - 1)];
  const i = ts.indexOf(t);
  const put = (patch: Partial<NoteTypeEdit['templates'][number]>) =>
    set({ ...edit, templates: ts.map((x, j) => (j === i ? { ...x, ...patch } : x)) });
  const cards = t.from === null ? 0 : (view.templates.find((v) => v.name === t.from)?.cards ?? 0);
  return (
    <div className="nt-cards">
      <div className="nt-row">
        {ts.map((x, j) => (
          <button key={j} className={'chip' + (j === i ? ' on' : '')} onClick={() => setCard(j)}>{x.name || '(unnamed)'}</button>
        ))}
        {view.cloze ? null : (
          <button className="chip" onClick={() => {
            set({
              ...edit,
              templates: [...ts, {
                name: freshName('Card', ts.map((x) => x.name)), from: null,
                front: `{{${edit.fields[edit.fields.length > 1 ? 1 : 0].name}}}`,
                back: `{{FrontSide}}\n\n<hr id=answer>\n\n{{${edit.fields[0].name}}}`,
              }],
            });
            setCard(ts.length);
          }}>+ Card type</button>
        )}
      </div>
      <div className="nt-row">
        <input className="nt-input" aria-label="Card type name" value={t.name} onChange={(e) => put({ name: e.target.value })} />
        <span className="muted grow">{t.from === null ? 'New card type' : `${cards} card${cards === 1 ? '' : 's'}`}</span>
        {view.cloze ? null : <>
          <button className="btn small" disabled={i === 0} onClick={() => { set({ ...edit, templates: moved(ts, i, -1) }); setCard(i - 1); }} aria-label="Move left" title="Move left">←</button>
          <button className="btn small" disabled={i === ts.length - 1} onClick={() => { set({ ...edit, templates: moved(ts, i, 1) }); setCard(i + 1); }} aria-label="Move right" title="Move right">→</button>
          <button className="btn small" disabled={ts.length === 1 || cards > 0}
            title={cards > 0 ? 'Card types that have cards cannot be removed here' : undefined}
            onClick={() => { set({ ...edit, templates: ts.filter((_, j) => j !== i) }); setCard(Math.max(0, i - 1)); }}>Remove</button>
        </>}
      </div>
      <label className="nt-label">Front template</label>
      <textarea className="nt-code" spellCheck={false} value={t.front} onChange={(e) => put({ front: e.target.value })} />
      <label className="nt-label">Back template</label>
      <textarea className="nt-code" spellCheck={false} value={t.back} onChange={(e) => put({ back: e.target.value })} />
      <p className="muted nt-help">{'Use {{Field}} for a field, {{FrontSide}} for the front, {{#Field}}…{{/Field}} to show something only when a field has text, and {{type:Field}} for a typed answer.'}</p>
    </div>
  );
}

function Editor({ name, onSaved }: { name: string; onSaved: (newName: string) => void }) {
  const [view, setView] = useState<NoteTypeView | null>(null);
  const [edit, setEdit] = useState<NoteTypeEdit | null>(null);
  const [tab, setTab] = useState<Tab>('fields');
  const [card, setCard] = useState(0);
  const [back, setBack] = useState(false);
  const [preview, setPreview] = useState<NoteTypePreview | null>(null);
  const [error, setError] = useState<string | null>(null);
  const themeTick = useStore((s) => s.themeTick);
  const seq = useRef(0);

  useEffect(() => {
    getNoteType(name).then((v) => { setView(v); setEdit(editFrom(v)); setCard(0); setTab('fields'); });
  }, [name]);

  useEffect(() => {
    if (!edit) return;
    const n = ++seq.current;
    const t = setTimeout(() => {
      previewNoteType(name, edit)
        .then((p) => { if (n === seq.current) { setPreview(p); setError(null); } })
        .catch((e) => { if (n === seq.current) setError(String(e)); });
    }, 200);
    return () => clearTimeout(t);
  }, [edit, name]);

  const cards = preview?.cards ?? [];
  const shown = cards[Math.min(card, cards.length - 1)];
  // Stable between renders: the frame is only told again when this changes.
  const message = useMemo<CardMessage>(() => ({
    type: 'show', css: shown?.css ?? '', html: shown ? (back ? shown.answer : shown.question) : '',
    ord: shown?.ord ?? 1, nexti: shown ? shown.nexti_style : true, dark: isDark(), vars: cardVars(),
  }), [shown, back, themeTick]);
  if (!view || !edit) return <div className="nt-main" />;
  const unchanged = JSON.stringify(edit) === JSON.stringify(editFrom(view));
  const save = async () => {
    try {
      notify(await saveNoteType(name, edit));
      refresh();
      onSaved(edit.name.trim());
    } catch { /* notified */ }
  };
  return (
    <div className="nt-main">
      <div className="toolbar">
        <input className="nt-input nt-title" aria-label="Note type name" value={edit.name}
          onChange={(e) => setEdit({ ...edit, name: e.target.value })} />
        <span className="muted">{`${view.cloze ? 'Cloze · ' : ''}${view.notes} note${view.notes === 1 ? '' : 's'}`}</span>
        <div className="grow" />
        <div className="ed-tabs">
          {(['fields', 'cards', 'styling'] as Tab[]).map((t) => (
            <button key={t} className={'chip' + (tab === t ? ' on' : '')} onClick={() => setTab(t)}>
              {t === 'fields' ? 'Fields' : t === 'cards' ? 'Card types' : 'Styling'}
            </button>
          ))}
        </div>
      </div>
      <div className="nt-body">
        <div className="nt-col">
          {tab === 'fields' ? <FieldsTab edit={edit} view={view} set={setEdit} /> : null}
          {tab === 'cards' ? <CardsTab edit={edit} view={view} set={setEdit} card={card} setCard={setCard} /> : null}
          {tab === 'styling'
            ? <div className="nt-cards">
              <label className="nt-label">CSS shared by every card of this type</label>
              <textarea className="nt-code tall" spellCheck={false} value={edit.css} onChange={(e) => setEdit({ ...edit, css: e.target.value })} />
            </div>
            : null}
        </div>
        <div className="ed-preview">
          <div className="ed-preview-head">
            <div className="ed-name grow">Preview</div>
            <div className="ed-tabs">
              {cards.map((_, i) => (
                <button key={i} className={'chip' + (i === card ? ' on' : '')} onClick={() => setCard(i)}>
                  {view.cloze ? `c${i + 1}` : (edit.templates[i]?.name ?? `Card ${i + 1}`)}
                </button>
              ))}
              <button className="chip" onClick={() => setBack(!back)}>{back ? 'Back' : 'Front'}</button>
            </div>
          </div>
          <div className="ed-card"><CardFrame title="Card preview" message={message} /></div>
          <div className="ed-note">{view.notes ? 'Shows your most recently changed note of this type.' : 'No notes yet: field names stand in for their contents.'}</div>
        </div>
      </div>
      <div className="ed-actions">
        <span className={'nt-summary' + (preview && !preview.ok && !unchanged ? ' berror' : ' muted')}>
          {error ?? (unchanged ? 'No changes.' : preview?.summary ?? '')}
        </span>
        <div className="grow" />
        <button className="btn" disabled={unchanged} onClick={() => setEdit(editFrom(view))}>Revert</button>
        <button className="btn primary" disabled={unchanged || !preview?.ok || !!error} onClick={save}>Save</button>
      </div>
    </div>
  );
}

export function NoteTypes() {
  const [rows, setRows] = useState<NoteTypeRow[] | null>(null);
  const [sel, setSel] = useState<string | null>(null);
  const [tick, setTick] = useState(0);
  useEffect(() => {
    listNoteTypes().then((r) => {
      setRows(r);
      setSel((s) => (s && r.some((x) => x.name === s) ? s : r[0]?.name ?? null));
    });
  }, [tick]);
  if (rows && !rows.length) {
    return <>
      <div className="toolbar"><div className="title">Note types</div></div>
      <div className="empty"><h2>No note types yet</h2><div>Import an Anki package first: its note types show up here.</div></div>
    </>;
  }
  return (
    <div className="nt">
      <aside className="nt-side">
        <div className="title">Note types</div>
        {(rows ?? []).map((r) => (
          <button key={r.name} className={'nt-item' + (r.name === sel ? ' on' : '')} onClick={() => setSel(r.name)}>
            <span className="grow">{r.name}</span><span className="muted">{r.notes}</span>
          </button>
        ))}
      </aside>
      {sel ? <Editor key={`${sel}#${tick}`} name={sel} onSaved={(n) => { setSel(n); setTick((t) => t + 1); }} /> : null}
    </div>
  );
}

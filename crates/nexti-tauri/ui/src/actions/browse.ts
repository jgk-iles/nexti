// Browse: search every card, see them in a table, and act on many at once
// (suspend, move, tag). Rows and actions come from Rust (src/browse.rs).
import { getState, setState, update, type BrowseState } from '../store';
import { call, invoke, notify } from '../tauri';
import type { BrowseNote, BrowseResult, BrowseRow } from '../types';
import { plural } from '../util';
import { refresh } from './app';
import { editNote } from './editor';

export async function loadBrowse(): Promise<void> {
  const b = getState().browse;
  let rows: BrowseRow[] = [];
  let total = 0;
  let error: string | null = null;
  try {
    const r = await invoke<BrowseResult>('browse', { query: b.query, limit: 2000 });
    rows = r.rows;
    total = r.total;
  } catch (e) {
    error = String(e);
  }
  const ids = new Set(rows.map((r) => r.card));
  const sel = new Set([...b.sel].filter((id) => ids.has(id)));
  const sorted = sortRows({ ...b, rows, focus: Math.min(b.focus, rows.length - 1) });
  update('browse', { rows: sorted.rows, focus: sorted.focus, total, error, sel });
  await loadBrowseNote();
}

async function loadBrowseNote(): Promise<void> {
  const b = getState().browse;
  const row = b.rows[b.focus];
  const note = row ? await invoke<BrowseNote>('browse_note', { note: row.note }).catch(() => null) : null;
  update('browse', { note });
}

export function dueText(r: BrowseRow): string {
  if (r.queue === 'suspended') return 'suspended';
  if (r.state === 'new') return 'new';
  if (!r.due) return '';
  const days = Math.round((new Date(r.due).getTime() - Date.now()) / 86400000);
  if (days <= 0) return 'today';
  if (days === 1) return 'tomorrow';
  if (days < 60) return `in ${days}d`;
  return new Date(r.due).toLocaleDateString();
}

/** Rows in the chosen column's order, keeping the focused row focused. */
export function sortRows(b: Pick<BrowseState, 'rows' | 'focus' | 'sort'>): { rows: BrowseRow[]; focus: number } {
  if (!b.sort) return { rows: b.rows, focus: b.focus };
  const { key, dir } = b.sort;
  const val = (r: BrowseRow): number | string => {
    const v = r[key];
    if (key === 'due') return r.state === 'new' ? Infinity : (r.due ? Date.parse(r.due) : Infinity);
    if (Array.isArray(v)) return v.join(' ').toLowerCase();
    if (typeof v === 'string') return v.toLowerCase();
    return typeof v === 'number' ? v : -Infinity;
  };
  const focused = b.rows[b.focus]?.card;
  const rows = [...b.rows].sort((x, y) => (val(x) < val(y) ? -dir : val(x) > val(y) ? dir : 0));
  return { rows, focus: rows.findIndex((r) => r.card === focused) };
}

export function setSort(key: string): void {
  const b = getState().browse;
  const on = b.sort?.key === key;
  const sort = on ? (b.sort!.dir === 1 ? { key, dir: -1 as const } : null) : { key, dir: 1 as const };
  update('browse', { sort });
  if (!sort) loadBrowse();
  else update('browse', sortRows({ ...getState().browse, sort }));
}

export function search(query: string): void {
  update('browse', { query, focus: -1, sel: new Set() });
  loadBrowse();
}

export function selectedRows(b: BrowseState = getState().browse): BrowseRow[] {
  if (b.sel.size) return b.rows.filter((r) => b.sel.has(r.card));
  return b.focus >= 0 ? [b.rows[b.focus]] : [];
}

export async function clickRow(i: number, e: { shiftKey: boolean; ctrlKey: boolean; metaKey: boolean }): Promise<void> {
  const b = getState().browse;
  const id = b.rows[i].card;
  let sel = new Set(b.sel);
  let anchor = b.anchor;
  if (e.shiftKey && b.anchor >= 0) {
    const [lo, hi] = [Math.min(b.anchor, i), Math.max(b.anchor, i)];
    for (let k = lo; k <= hi; k++) sel.add(b.rows[k].card);
  } else if (e.ctrlKey || e.metaKey) {
    if (sel.has(id)) sel.delete(id); else sel.add(id);
    anchor = i;
  } else {
    sel = new Set([id]);
    anchor = i;
  }
  update('browse', { sel, anchor, focus: i });
  await loadBrowseNote();
}

export async function moveFocus(delta: number, extend = false): Promise<void> {
  const b = getState().browse;
  if (!b.rows.length) return;
  const i = Math.max(0, Math.min(b.rows.length - 1, (b.focus < 0 ? -1 : b.focus) + delta));
  const card = b.rows[i].card;
  if (extend) update('browse', { sel: new Set([...b.sel, card]), focus: i });
  else update('browse', { sel: new Set([card]), anchor: i, focus: i });
  requestAnimationFrame(() => document.querySelector('#screen-browse .brow.focus')?.scrollIntoView({ block: 'nearest' }));
  await loadBrowseNote();
}

export function selectAll(): void {
  update('browse', { sel: new Set(getState().browse.rows.map((r) => r.card)) });
}

async function browseAction(command: string, args: Record<string, unknown>, message: string): Promise<void> {
  try { await call(command, args); } catch { return; }
  notify(message);
  await loadBrowse();
  refresh();
}

export function toggleSuspend(): void {
  const rows = selectedRows();
  if (!rows.length) return;
  const suspend = rows.some((r) => r.queue !== 'suspended');
  browseAction('browse_suspend', { cards: rows.map((r) => r.card), suspend },
    `${suspend ? 'Suspended' : 'Unsuspended'} ${plural(rows.length, 'card')} (undo it from History)`);
}

export function moveCardsPrompt(): void {
  const rows = selectedRows();
  if (!rows.length) return;
  setState({
    prompt: {
      label: `Move ${plural(rows.length, 'card')} to`,
      placeholder: 'Deck name',
      decks: true,
      onDone: (deck) => browseAction('browse_move', { cards: rows.map((r) => r.card), deck }, `Moved ${rows.length} to ${deck}`),
    },
  });
}

export function tagsPrompt(remove: boolean): void {
  const rows = selectedRows();
  if (!rows.length) return;
  const notes = [...new Set(rows.map((r) => r.note))];
  setState({
    prompt: {
      label: remove ? `Remove tags from ${plural(notes.length, 'note')}` : `Add tags to ${plural(notes.length, 'note')}`,
      placeholder: 'Tags, separated by spaces',
      decks: false,
      onDone: (text) => {
        const tags = text.split(/\s+/).filter(Boolean);
        browseAction('browse_tags', { notes, add: remove ? [] : tags, remove: remove ? tags : [] },
          `${remove ? 'Removed' : 'Added'} tags on ${plural(notes.length, 'note')}`);
      },
    },
  });
}

/** Keys on the browse screen (when not typing); true when handled. */
/** Open the focused card's note in the editor. */
export function editFocused(): void {
  const b = getState().browse;
  const row = b.rows[b.focus] ?? selectedRows(b)[0];
  if (row) editNote(row.note);
}

export function browseKey(e: KeyboardEvent): boolean {
  const key = e.key;
  if (key === 'j' || key === 'ArrowDown') { e.preventDefault(); moveFocus(1, e.shiftKey); return true; }
  if (key === 'k' || key === 'ArrowUp') { e.preventDefault(); moveFocus(-1, e.shiftKey); return true; }
  if (key === '/') { e.preventDefault(); document.querySelector<HTMLInputElement>('#screen-browse .bsearch')?.focus(); return true; }
  if (key === 's') { toggleSuspend(); return true; }
  if (key === 'm') { e.preventDefault(); moveCardsPrompt(); return true; }
  if (key === 't') { e.preventDefault(); tagsPrompt(false); return true; }
  if (key === 'e' || key === 'Enter') { e.preventDefault(); editFocused(); return true; }
  if ((e.ctrlKey || e.metaKey) && key === 'a') { e.preventDefault(); selectAll(); return true; }
  return false;
}

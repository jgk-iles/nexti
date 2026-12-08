// App-wide actions: loading the overview, polling for writes from other
// processes, moving between screens, import/export and undo.
import { getState, setState, type Screen } from '../store';
import { call, invoke, notify } from '../tauri';
import type { HistoryEntry, Overview, TokenView } from '../types';
import { hasChildren, revealed } from './decks';
import { loadNext } from './study';
import { loadBrowse } from './browse';
import { loadSync } from './sync';
import { loadAgents } from './agents';
import { openEditor, focusFirstEmpty } from './editor';

export async function refresh(): Promise<void> {
  const o = await call<Overview>('overview');
  const s = getState();
  let collapsed = s.collapsed;
  let foldedOnce = s.foldedOnce;
  // Trees start folded, the first time decks are seen.
  if (!foldedOnce && o.decks.length) {
    foldedOnce = true;
    collapsed = new Set(collapsed);
    o.decks.forEach((d, i) => { if (hasChildren(o.decks, i)) collapsed.add(d.id); });
  }
  const selected = Math.min(s.selected, Math.max(0, o.decks.length - 1));
  setState({
    decks: o.decks,
    proposals: o.proposals,
    dataVersion: o.data_version,
    collapsed,
    foldedOnce,
    selected: revealed(o.decks, collapsed, selected),
  });
}

// Pick up writes from other processes (an agent over MCP, the CLI, the GPUI
// app) without hammering SQLite: about every 1.5 s.
export async function poll(): Promise<void> {
  try {
    const v = await invoke<number>('data_version');
    if (v !== getState().dataVersion) {
      const before = getState().proposals.length;
      await refresh();
      if (getState().screen === 'history') await loadHistory();
      const { proposals } = getState();
      if (proposals.length > before) {
        const who = proposals[proposals.length - 1].who;
        notify(`${who} proposed changes: ${proposals.length} waiting for review (P)`);
      }
    }
  } catch { /* shown by call() elsewhere */ }
}

export function go(screen: Screen): void {
  if (screen === 'tokens') { setState({ newSecret: null }); loadTokens(); }
  if (screen === 'sync') loadSync();
  if (screen === 'browse') loadBrowse();
  if (screen === 'agents') loadAgents();
  setState({ screen, prompt: null, detail: false, moreOpen: false });
  if (screen === 'history') loadHistory();
}

export async function openAdd(): Promise<void> {
  const s = getState();
  setState({ screen: 'add', detail: false, moreOpen: false, editor: s.dock ? s.editor : { ...s.editor, panelOpen: false } });
  await openEditor();
  focusFirstEmpty();
}

export async function importPackage(): Promise<void> {
  const line = await call<string | null>('import');
  if (line) {
    notify(line);
    await refresh();
  }
}

export async function exportPackage(): Promise<void> {
  const line = await call<string | null>('export');
  if (line) notify(line);
}

export async function undo(): Promise<void> {
  const had = await call<boolean>('undo');
  notify(had ? 'Undid the last answer' : 'Nothing to undo');
  const s = getState();
  if (s.screen === 'study' && had && s.study) {
    setState({ study: { ...s.study, answered: Math.max(0, s.study.answered - 1) } });
    await loadNext();
  } else {
    await refresh();
  }
}

// ---------- history ----------
export async function loadHistory(): Promise<void> {
  const history = await call<HistoryEntry[]>('history', { limit: 200 });
  setState((s) => ({ history, historyPos: Math.min(s.historyPos, Math.max(0, history.length - 1)) }));
}

export async function undoChange(id: string): Promise<void> {
  try {
    const lines = await call<string[]>('undo_changes', { ids: [id] });
    notify(lines.join('; '));
  } catch { return; }
  await refresh();
  await loadHistory();
}

export function moveHistory(by: number): void {
  setState((s) => ({ historyPos: Math.max(0, Math.min(s.history.length - 1, s.historyPos + by)) }));
  requestAnimationFrame(() => document.querySelector('.hrow.sel')?.scrollIntoView({ block: 'nearest' }));
}

// ---------- API tokens ----------
export async function loadTokens(): Promise<void> {
  setState({ tokens: await call<TokenView[]>('tokens') });
}

export async function createToken(form: { name: string; scopes: string[]; decks: string; auto: boolean }): Promise<boolean> {
  try {
    const newSecret = await call<string>('token_create', {
      name: form.name,
      scopes: form.scopes,
      decks: form.decks.split(','),
      auto: form.auto,
    });
    setState({ newSecret });
  } catch { return false; }
  await loadTokens();
  return true;
}

export async function revokeToken(id: string): Promise<void> {
  try { await call('token_revoke', { id }); } catch { return; }
  notify('Token revoked');
  await loadTokens();
}

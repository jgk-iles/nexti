// The Add screen: write a note with your agent beside you. The note is a
// draft kept in the collection (crates/nexti-store/src/draft.rs), so the
// pairing agent's MCP server reads it and suggests edits; suggestions show
// on the fields until you accept (Tab) or dismiss (Esc) them.
//
// Field editors are contenteditable elements React does not control: they
// register a getter here (so a save reads what is typed) and take new
// values from the view whenever `editor.sync` is bumped.
import { getState, update, type EditorState } from '../store';
import { call, invoke, notify } from '../tauri';
import type { Screen } from '../store';
import type { Added, Choices, Draft, EditorView, PreviewCard } from '../types';
import { cardVars, isDark } from '../util';
import { go, refresh } from './app';
import { cancelPair, sendToAgent } from './pair';

export const AGENT_CONTEXT =
  '[Nexti: the user is writing a note in the Add screen. Read it with get_editor_note and ' +
  'make changes with suggest_editor_edit; they show on the note for the user to accept. ' +
  'Only use add_notes if they ask for more notes.]';

export const AGENT_EDIT_CONTEXT =
  '[Nexti: the user is editing a saved note in the editor. Read it with get_editor_note and ' +
  'make changes with suggest_editor_edit; they show on the note for the user to accept, and ' +
  'nothing is saved until the user saves. Only use add_notes if they ask for more notes.]';

export const QUICK_ACTIONS: [string, string][] = [
  ['Fill the back', 'Fill in the empty fields of this note.'],
  ['Make it a cloze', 'Rewrite this as a cloze deletion if that would work better, and tell me which note type to switch to.'],
  ['Tighten it', 'Make this note shorter and clearer: one fact, minimum words, unambiguous question.'],
  ['Check the facts', 'Check this note for factual errors and suggest corrections.'],
  ['3 more like this', 'Propose 3 more notes like this one, in the same deck and note type.'],
];

// ---------- live inputs ----------
const fieldGetters = new Map<string, () => string>();
let tagsGetter: (() => string) | null = null;
let fieldsRoot: HTMLElement | null = null;
let panelInput: HTMLTextAreaElement | null = null;

export function registerField(name: string, get: () => string): () => void {
  fieldGetters.set(name, get);
  return () => { if (fieldGetters.get(name) === get) fieldGetters.delete(name); };
}
export function registerTags(get: (() => string) | null): void { tagsGetter = get; }
export function registerFieldsRoot(el: HTMLElement | null): void { fieldsRoot = el; }
export function registerPanelInput(el: HTMLTextAreaElement | null): void { panelInput = el; }

const ed = (): EditorState => getState().editor;
const resync = (keepFocused = false) => ({ sync: ed().sync + 1, keepFocused });

/** The draft as the editor shows it right now. */
export function currentDraft(): Draft {
  const v = ed().view!;
  const d: Draft = { ...v.draft, fields: { ...v.draft.fields } };
  for (const [name, get] of fieldGetters) d.fields[name] = get();
  if (tagsGetter) d.tags = tagsGetter().split(/\s+/).filter(Boolean);
  return d;
}

/** A new view from Rust: field editors take its values. */
function setView(view: EditorView | null): void {
  update('editor', { view, ...resync() });
  updatePreview();
}

// ---------- data ----------
let dataVersion: number | null = null;
let saveTimer: ReturnType<typeof setTimeout> | null = null;

export async function openEditor(): Promise<void> {
  const s = getState();
  const sel = s.decks[s.selected];
  const choices = await call<Choices>('editor_choices');
  update('editor', { choices });
  setView(await call<EditorView | null>('editor_open', { deck: sel ? sel.name : null }));
  dataVersion = await call<number>('data_version');
}

export const saving = (): boolean => saveTimer !== null;

export function scheduleSave(): void {
  if (saveTimer) clearTimeout(saveTimer);
  saveTimer = setTimeout(saveNow, 350);
}

export async function saveNow(): Promise<void> {
  if (saveTimer) clearTimeout(saveTimer);
  saveTimer = null;
  if (!ed().view) return;
  const view = await call<EditorView | null>('editor_save', { draft: currentDraft() });
  // Keep what's typed; take everything else (card count, duplicates).
  update('editor', { view });
  updatePreview();
}

export async function changeChoice(key: 'deck' | 'note_type', value: string): Promise<void> {
  const d = currentDraft();
  d[key] = value;
  setView(await call<EditorView | null>('editor_save', { draft: d }));
}

/** The note type picker: "#io" adds Anki's image occlusion type first. */
export async function pickType(value: string): Promise<void> {
  if (value === '#io') {
    value = await call<string>('occlusion_note_type');
    update('editor', { choices: await call<Choices>('editor_choices') });
  }
  await changeChoice('note_type', value);
}

export async function addNote(): Promise<void> {
  const v = ed().view;
  if (!v || !v.cards) {
    notify(v?.cloze ? 'Add a cloze like {{c1::answer}} first (Ctrl Shift C)' : 'Fill in the first field first');
    return;
  }
  const editing = !!v.draft.editing;
  await saveNow();
  const r = await call<Added>('editor_add');
  notify(r.line);
  update('editor', { card: 0, back: false });
  setView(r.view);
  refresh();
  if (editing && returnTo) leaveEdit();
  else focusFirstEmpty();
}

// Where to go back to after editing a saved note (the browser).
let returnTo: Screen | null = null;

/** Open a saved note in the editor; Save or Cancel comes back here. */
export async function editNote(note: string): Promise<void> {
  if (saveTimer) await saveNow();
  const from = getState().screen;
  const choices = await call<Choices>('editor_choices');
  const view = await call<EditorView | null>('editor_edit', { note });
  returnTo = from === 'add' ? null : from;
  update('editor', { choices, card: 0, back: false });
  go('add');
  setView(view);
  dataVersion = await call<number>('data_version');
  focusFirstEmpty();
}

/** Leave a saved note without saving. */
export async function stopEditing(): Promise<void> {
  if (saveTimer) clearTimeout(saveTimer);
  saveTimer = null;
  setView(await call<EditorView | null>('editor_stop_editing'));
  leaveEdit();
}

function leaveEdit(): void {
  const back = returnTo;
  returnTo = null;
  if (back) go(back);
}

export async function clearNote(): Promise<void> {
  setView(await call<EditorView | null>('editor_clear'));
  focusFirstEmpty();
}

async function resolveSuggestion(id: string, fields: string[], tags: boolean, accept: boolean): Promise<void> {
  if (saveTimer) await saveNow();
  setView(await call<EditorView | null>('editor_resolve', { id, fields, tags, accept }));
}

export function suggestionFor(view: EditorView, name: string) {
  return view.suggestions.find((s) => (name === '#tags' ? s.tags : name in s.fields));
}

/** Accept or dismiss what is suggested for one field (from every agent). */
export async function resolveField(name: string, accept: boolean): Promise<void> {
  for (const s of ed().view?.suggestions ?? []) {
    if (name === '#tags' ? s.tags : name in s.fields) {
      await resolveSuggestion(s.id, name === '#tags' ? [] : [name], name === '#tags', accept);
    }
  }
}

async function resolveAll(accept: boolean): Promise<void> {
  for (const s of [...(ed().view?.suggestions ?? [])]) await resolveSuggestion(s.id, [], false, accept);
}

// Writes by the agent's MCP server (another process) bump data_version.
export async function pollEditor(): Promise<void> {
  if (getState().screen !== 'add' || !ed().view) return;
  try {
    const v = await invoke<number>('data_version');
    if (v === dataVersion) return;
    dataVersion = v;
    const next = await invoke<EditorView | null>('editor_state');
    if (!next) return;
    const before = ed().view?.suggestions.length ?? 0;
    update('editor', { view: next, ...resync(true) });
    updatePreview();
    if (next.suggestions.length > before) notify(`${next.suggestions[0].who} suggested changes: Tab to accept, Esc to dismiss`);
  } catch { /* reported elsewhere */ }
}

// ---------- preview ----------
let previewSeq = 0;

export async function updatePreview(): Promise<void> {
  if (getState().screen !== 'add' || !ed().view) return;
  const seq = ++previewSeq;
  const previews = await call<PreviewCard[]>('editor_preview', { suggested: true });
  if (seq !== previewSeq) return;
  const card = Math.min(ed().card, Math.max(0, previews.length - 1));
  update('editor', { previews, card });
  sendPreview();
}

/** Build the preview frame's message (also on a theme change). */
export function sendPreview(): void {
  const e = ed();
  const c: PreviewCard | undefined = e.previews[e.card];
  // An empty card still gets the theme, so the frame isn't left white.
  update('editor', {
    message: {
      type: 'show', css: c ? c.css : '', html: c ? (e.back ? c.answer : c.question) : '', ord: c ? c.ord : 1,
      nexti: c ? c.nexti_style : true, dark: isDark(), vars: cardVars(),
    },
  });
}

export function showPreviewCard(i: number): void { update('editor', { card: i }); updatePreview(); }
export function flipPreview(): void { update('editor', { back: !ed().back }); updatePreview(); }

// ---------- agent panel ----------
export function togglePanel(): void {
  setPanel(!ed().panelOpen);
}

/** Open or close the agent panel. Remembered only where it docks beside
 *  the form; on narrower windows it covers the form, so it opens on demand. */
export function setPanel(panelOpen: boolean): void {
  if (getState().dock) localStorage.setItem('nexti.addPanel', panelOpen ? 'open' : 'closed');
  update('editor', { panelOpen });
  if (panelOpen) requestAnimationFrame(() => panelInput?.focus());
}

export async function sendFromPanel(text: string): Promise<boolean> {
  const p = getState().pair;
  if (!text.trim() || !p?.ready || p.busy) return false;
  if (saveTimer) await saveNow();
  return sendToAgent(text, ed().view?.draft.editing ? AGENT_EDIT_CONTEXT : AGENT_CONTEXT);
}

// ---------- keys ----------
const inputs = (): HTMLElement[] => [...(fieldsRoot?.querySelectorAll<HTMLElement>('.ed-input[contenteditable]') ?? [])];

export function focusFirstEmpty(): void {
  requestAnimationFrame(() => {
    const all = inputs();
    (all.find((el) => !el.textContent?.trim()) || all[0])?.focus();
  });
}

/** Focus an editor and put the caret just after some text in it. */
function caretAfter(el: HTMLElement, text: string): void {
  el.focus();
  const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const at = (node.textContent ?? '').lastIndexOf(text);
    if (at >= 0) {
      const r = document.createRange();
      r.setStart(node, at + text.length);
      r.collapse(true);
      const s = window.getSelection()!;
      s.removeAllRanges();
      s.addRange(r);
      return;
    }
  }
}

type Modify = Selection & { modify(alter: string, direction: string, granularity: string): void };

function insertCloze(sameNumber: boolean): void {
  const el = document.activeElement as HTMLElement | null;
  if (!el || !el.classList.contains('ed-input') || !fieldsRoot) return;
  const all = fieldsRoot.innerText.match(/\{\{c(\d+)::/g) || [];
  const max = all.reduce((m, s) => Math.max(m, Number(s.slice(3, -2))), 0);
  const n = sameNumber ? Math.max(1, max) : max + 1;
  const sel = window.getSelection()?.toString() ?? '';
  document.execCommand('insertText', false, `{{c${n}::${sel}}}`);
  if (!sel) {
    // Put the caret inside the braces, ready to type the answer.
    const s = window.getSelection() as Modify;
    s.modify('move', 'backward', 'character');
    s.modify('move', 'backward', 'character');
  }
  const e = ed();
  if (!e.view?.cloze) {
    // Clozes only work in a cloze note type: switch, carrying fields over,
    // and put the caret back where it was.
    const cloze = e.choices.note_types.find((t) => t.cloze);
    if (cloze) {
      const index = inputs().indexOf(el);
      changeChoice('note_type', cloze.name).then(() => {
        notify(`Switched to ${cloze.name} for the cloze`);
        requestAnimationFrame(() => {
          const target = inputs()[index];
          if (target) caretAfter(target, `{{c${n}::${sel}`);
        });
      });
      return;
    }
  }
  scheduleSave();
}

/** Keys on the Add screen; returns true when handled. */
export function editorKey(e: KeyboardEvent): boolean {
  const ctrl = e.ctrlKey || e.metaKey;
  const key = e.key;
  if (ctrl && key === 'Enter') { e.preventDefault(); addNote(); return true; }
  if (ctrl && (key === 'j' || key === 'J')) {
    e.preventDefault();
    if (!ed().panelOpen) togglePanel();
    else panelInput?.focus();
    return true;
  }
  if (ctrl && e.shiftKey && (key === 'C' || key === 'c')) { e.preventDefault(); insertCloze(e.altKey); return true; }
  if (ctrl && (key === 'p' || key === 'P')) { e.preventDefault(); flipPreview(); return true; }
  const target = e.target as Element | null;
  const inPanel = target?.closest?.('.ed-panel');
  if (inPanel) {
    if (key === 'Escape') {
      if (getState().pair?.busy) cancelPair();
      else focusFirstEmpty();
      return true;
    }
    return false;
  }
  const { focused, view } = ed();
  if (key === 'Tab' && !e.shiftKey && focused && view && suggestionFor(view, focused)) {
    e.preventDefault(); resolveField(focused, true); return true;
  }
  if (key === 'Escape') {
    if (focused && view && suggestionFor(view, focused)) resolveField(focused, false);
    else if (view?.suggestions.length) resolveAll(false);
    else if (view?.draft.editing) stopEditing();
    else { if (saveTimer) saveNow(); go('decks'); }
    return true;
  }
  return false;
}

export const setFocused = (focused: string | null): void => update('editor', { focused });

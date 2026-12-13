// Keyboard shortcuts, by screen. One document-level handler; the card
// frames forward their keys here too (they have focus while studying).
import { getState } from '../store';
import { go, openAdd, importPackage, exportPackage, undo, undoChange, moveHistory } from './app';
import { hasChildren, moveSelection, parentOf, selectDeck, studyTarget, toggleFold } from './decks';
import { backToDecks, openDeck, rate, replay, reveal } from './study';
import { clampPos, decide, decideItem, flipReview, moveReview, reviewItems } from './proposals';
import { browseKey } from './browse';
import { editorKey } from './editor';
import { syncNow } from './sync';
import { cancelPair } from './pair';
import { toggleSidebar } from './layout';

/** The parts of a key event the handler reads (frames send these). */
export interface KeyLike {
  key: string;
  ctrlKey: boolean;
  metaKey: boolean;
  shiftKey: boolean;
  altKey?: boolean;
  target?: EventTarget | null;
  preventDefault(): void;
}

export function frameKey(key: string, ctrl: boolean): KeyLike {
  return { key, ctrlKey: !!ctrl, metaKey: false, shiftKey: false, altKey: false, target: null, preventDefault() {} };
}

export function handleKey(e: KeyLike): void {
  const target = e.target as Element | null | undefined;
  const typing = target?.closest?.('textarea,input,select');
  const key = e.key;
  const s = getState();
  if ((e.ctrlKey || e.metaKey) && key === '\\') { e.preventDefault(); toggleSidebar(); return; }
  if (s.screen === 'add') {
    editorKey(e as KeyboardEvent);
    return;
  }
  if (s.screen === 'pair') {
    if (key === 'Escape') {
      if (s.pair?.busy) cancelPair();
      else go('decks');
    }
    return;
  }
  if (typing) return;
  const ctrl = e.ctrlKey || e.metaKey;
  if (ctrl && key === 'z') { undo(); return; }
  if (s.screen === 'study') {
    const st = s.study;
    if (key === 'Escape') backToDecks();
    else if (key === ' ' || key === 'Enter') { e.preventDefault(); if (st?.shown) rate(st.suggested || 3); else reveal(); }
    else if (['1', '2', '3', '4'].includes(key)) rate(Number(key));
    else if (key === 'u') undo();
    else if (key === 'r' || key === 'R') { e.preventDefault(); replay(); }
    return;
  }
  if (s.screen === 'browse' && browseKey(e as KeyboardEvent)) return;
  if (key === 'Escape' && s.screen !== 'decks') { go('decks'); return; }
  if (key === 'b' && s.screen !== 'browse') { go('browse'); return; }
  if (key === 'p') { go('proposals'); return; }
  if (key === 'a' && s.screen !== 'proposals') { e.preventDefault(); openAdd(); return; }
  if (key === 'c') { e.preventDefault(); go('pair'); return; }
  if (key === 'i') { importPackage(); return; }
  if (key === 'e' && s.screen === 'decks') { exportPackage(); return; }
  if (key === 's' && s.screen === 'decks') { syncNow(); return; }
  if (key === 'y' && s.screen !== 'history') { go('history'); return; }
  if (s.screen === 'history') {
    const sel = s.history[s.historyPos];
    if (key === 'j' || key === 'ArrowDown') { e.preventDefault(); moveHistory(1); }
    else if (key === 'k' || key === 'ArrowUp') { e.preventDefault(); moveHistory(-1); }
    else if (key === 'z' && sel?.undoable) undoChange(sel.id);
    return;
  }
  if (s.screen === 'proposals') {
    const all = reviewItems(s.proposals);
    const sel = all[clampPos(s.reviewPos, all.length)];
    if (key === 'a') decide(null, true);
    else if (!sel) return;
    else if (key === 'j' || key === 'ArrowDown') { e.preventDefault(); moveReview(1); }
    else if (key === 'k' || key === 'ArrowUp') { e.preventDefault(); moveReview(-1); }
    else if (key === 'Enter') { e.preventDefault(); decideItem(sel.p.id, sel.item.index, true); }
    else if (key === 'x' || key === 'Delete' || key === 'Backspace') { e.preventDefault(); decideItem(sel.p.id, sel.item.index, false); }
    else if (key === ' ') { e.preventDefault(); flipReview(); }
    return;
  }
  if (s.screen !== 'decks') return;
  const { decks, collapsed, selected } = s;
  const sel = decks[selected];
  if (key === 'j' || key === 'ArrowDown') { e.preventDefault(); moveSelection(1); }
  else if (key === 'k' || key === 'ArrowUp') { e.preventDefault(); moveSelection(-1); }
  else if ((key === 'l' || key === 'ArrowRight') && sel && hasChildren(decks, selected)) {
    if (collapsed.has(sel.id)) toggleFold(sel.id);
    else moveSelection(1);
  } else if (key === 'h' || key === 'ArrowLeft') {
    if (sel && hasChildren(decks, selected) && !collapsed.has(sel.id)) toggleFold(sel.id);
    else {
      const p = parentOf(decks, selected);
      if (p !== null) selectDeck(p);
    }
  } else if (key === 'Enter') {
    const t = studyTarget(decks, collapsed, selected);
    if (t) openDeck(t.id);
  }
}

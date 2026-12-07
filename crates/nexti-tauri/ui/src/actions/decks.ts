// The deck tree: folding, selection and which deck Enter studies. Pure
// functions of the deck list take it as an argument, so they can be tested.
import { getState, setState } from '../store';
import type { DeckSummary } from '../types';
import { total } from '../util';

export const hasChildren = (decks: DeckSummary[], i: number): boolean =>
  i + 1 < decks.length && decks[i + 1].depth > decks[i].depth;

/** Indices of the decks shown, skipping those under folded parents. */
export function visibleDecks(decks: DeckSummary[], collapsed: Set<number>): number[] {
  const out: number[] = [];
  let hideDeeper: number | null = null;
  decks.forEach((d, i) => {
    if (hideDeeper !== null) {
      if (d.depth > hideDeeper) return;
      hideDeeper = null;
    }
    out.push(i);
    if (collapsed.has(d.id) && hasChildren(decks, i)) hideDeeper = d.depth;
  });
  return out;
}

export function parentOf(decks: DeckSummary[], i: number): number | null {
  const depth = decks[i]?.depth;
  for (let j = i - 1; j >= 0; j--) if (decks[j].depth < depth) return j;
  return null;
}

/** The selection moved up to the nearest visible ancestor. */
export function revealed(decks: DeckSummary[], collapsed: Set<number>, selected: number): number {
  const vis = visibleDecks(decks, collapsed);
  let sel = selected;
  while (decks.length && !vis.includes(sel)) {
    const p = parentOf(decks, sel);
    if (p === null) break;
    sel = p;
  }
  return sel;
}

/** The selected deck if it has cards due, else the first visible one that does. */
export function studyTarget(decks: DeckSummary[], collapsed: Set<number>, selected: number): DeckSummary | undefined {
  const sel = decks[selected];
  if (sel && total(sel.counts) > 0) return sel;
  const first = visibleDecks(decks, collapsed).map((i) => decks[i]).find((d) => total(d.counts) > 0);
  return first || sel;
}

export function scrollSelectedDeck(): void {
  requestAnimationFrame(() => document.querySelector('.row.deck.sel')?.scrollIntoView({ block: 'nearest' }));
}

export function moveSelection(by: number): void {
  const { decks, collapsed, selected } = getState();
  const vis = visibleDecks(decks, collapsed);
  if (!vis.length) return;
  const at = Math.max(0, vis.indexOf(selected));
  setState({ selected: vis[Math.min(vis.length - 1, Math.max(0, at + by))] });
  scrollSelectedDeck();
}

export function toggleFold(id: number): void {
  const { decks, collapsed, selected } = getState();
  const next = new Set(collapsed);
  if (next.has(id)) next.delete(id);
  else next.add(id);
  setState({ collapsed: next, selected: revealed(decks, next, selected) });
}

export function selectDeck(i: number): void {
  setState({ selected: i });
}

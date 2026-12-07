// Proposals: every change agents proposed, one row per card or edit, each
// accepted or rejected on its own, per proposal, or all at once.
import { getState, setState } from '../store';
import { call, notify } from '../tauri';
import type { Actor, Proposal, ProposalItem } from '../types';
import { plainText, plural } from '../util';
import { refresh } from './app';

const KIND_LABEL: Record<string, string> = {
  add_note: 'New card', update_note: 'Edit', set_tags: 'Tags', create_deck: 'New deck',
  move_cards: 'Move', suspend: 'Suspend', unsuspend: 'Unsuspend',
};
export const kindLabel = (item: ProposalItem): string => KIND_LABEL[item.kind] || 'Change';

export interface ReviewItem { p: Proposal; item: ProposalItem }
export const reviewItems = (proposals: Proposal[]): ReviewItem[] =>
  proposals.flatMap((p) => p.items.map((item) => ({ p, item })));

export function headline(item: ProposalItem): string {
  const filled = item.fields.map((f) => plainText(f.value)).filter((v) => v).slice(0, 2);
  return filled.length ? filled.join('  ·  ') : item.summary;
}

/** Position of the selected change in the flat list, kept valid. */
export function clampPos(pos: number, count: number): number {
  if (!count) return -1;
  return Math.min(Math.max(0, pos || 0), count - 1);
}

export function selectReview(pos: number): void {
  setState({ reviewPos: pos, reviewBack: true });
  requestAnimationFrame(() => document.querySelector('.item.sel')?.scrollIntoView({ block: 'nearest' }));
}

export function moveReview(by: number): void {
  const s = getState();
  const n = reviewItems(s.proposals).length;
  selectReview(Math.max(0, Math.min(n - 1, clampPos(s.reviewPos, n) + by)));
}

export const flipReview = (back?: boolean): void =>
  setState((s) => ({ reviewBack: back ?? !s.reviewBack }));

export function toggleProposalFold(id: string): void {
  const next = new Set(getState().foldedProposals);
  if (!next.delete(id)) next.add(id);
  setState({ foldedProposals: next });
}

async function afterDecision(): Promise<void> {
  await refresh();
  const s = getState();
  if (!s.proposals.length && s.screen === 'proposals') setState({ screen: 'decks' });
}

export async function decide(id: string | null, accept: boolean): Promise<void> {
  const n = await call<number>('decide', { id, accept });
  notify(`${accept ? 'Accepted' : 'Rejected'} ${plural(n, 'proposal')}`);
  await afterDecision();
}

/** Accept or reject one change; the rest of its proposal keeps waiting. */
export async function decideItem(id: string, index: number, accept: boolean): Promise<void> {
  // Remember the change after this one: indices shift once part of a
  // proposal is decided (and accepting a card can take its new deck along).
  const all = reviewItems(getState().proposals);
  const at = all.findIndex(({ p, item }) => p.id === id && item.index === index);
  const next = all[at + 1] || all[at - 1];
  await call('decide_items', { id, items: [index], accept });
  notify(`${accept ? 'Accepted' : 'Rejected'} 1 change`);
  await afterDecision();
  const found = next
    ? reviewItems(getState().proposals).findIndex(({ p, item }) => p.id === next.p.id && item.summary === next.item.summary)
    : -1;
  if (found >= 0 && getState().screen === 'proposals') selectReview(found);
}

export async function setAutoMode(actor: Actor, who: string, on: boolean): Promise<void> {
  try { await call('set_auto_mode', { actor, on }); } catch { return; }
  notify(on ? `${who}'s changes will apply without review (undo them in History)` : `${who}'s changes will wait for your review`);
  await refresh();
}

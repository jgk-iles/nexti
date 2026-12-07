// Study: next card, show answer (marking a typed answer first), rate, and
// audio controls. The card itself lives in a sandboxed iframe (CardFrame);
// `study.message` is what it is sent, set only when it should change.
import { getState, setState, update, type CardMessage, type Study } from '../store';
import { call, notify } from '../tauri';
import type { CardView, MarkedView } from '../types';
import { cardVars, isDark, total } from '../util';
import { refresh } from './app';

/** Imperative messages to the study frame (replay, stop, clear). */
let studyFrame: Window | null = null;
export function setStudyFrame(w: Window | null): void { studyFrame = w; }
export const postToStudyFrame = (msg: unknown): void => { studyFrame?.postMessage(msg, '*'); };

// Audio: the deck's options decide autoplay; the speaker button mutes it for
// this app (a local preference, not collection data).
export const audioMuted = (): boolean => localStorage.getItem('nexti.muteAutoplay') === '1';
export const hasMedia = (c: CardView): boolean => /data-sound=|data-tts-text=|class="nx-video"/.test(c.question + c.answer);

function message(s: Study): CardMessage | null {
  if (!s.card) return null;
  return {
    type: 'show',
    css: s.card.css,
    html: s.shown ? (s.marked || s.card.answer) : s.card.question,
    ord: s.card.ord,
    nexti: s.card.nexti_style,
    dark: isDark(),
    vars: cardVars(),
    answer: s.shown,
    autoplay: s.card.autoplay && !audioMuted(),
    replayQuestion: s.card.replay_question,
  };
}

/** (Re)send the current side to the card frame. */
export function sendCard(): void {
  const s = getState().study;
  if (!s || !s.card) return;
  update('study', { message: message(s) });
}

export function replay(): void { postToStudyFrame({ type: 'replay' }); }

export function toggleMute(): void {
  const muted = !audioMuted();
  localStorage.setItem('nexti.muteAutoplay', muted ? '1' : '0');
  if (muted) postToStudyFrame({ type: 'stop' });
  notify(muted ? 'Audio will not play automatically' : 'Audio plays automatically');
}

export async function openDeck(id: number): Promise<void> {
  const deck = getState().decks.find((d) => d.id === id);
  if (!deck) return;
  setState({
    study: {
      deck: id, path: deck.name.split('::'), card: null, shown: false, answered: 0,
      total: total(deck.counts), typed: '', marked: null, suggested: null, marking: false, message: null,
    },
    screen: 'study',
    notice: null,
  });
  await loadNext();
}

export async function loadNext(): Promise<void> {
  const s = getState().study;
  if (!s) return;
  const card = await call<CardView | null>('next_card', { deck: s.deck });
  update('study', { card, shown: false, typed: '', marked: null, suggested: null });
  sendCard();
}

export function setTyped(value: string): void {
  const s = getState().study;
  if (s && !s.shown) update('study', { typed: value });
}

export async function reveal(): Promise<void> {
  const s = getState().study;
  if (!s?.card || s.shown || s.marking) return;
  if (s.card.typed && s.typed.trim()) {
    // Mark the typed answer first, so the back appears once, already marked.
    update('study', { marking: true });
    try {
      const card = s.card;
      const r = await call<MarkedView>('mark_typed', { card: card.id, typed: s.typed });
      if (getState().study?.card !== card) return;
      update('study', { marked: r.answer, suggested: r.suggested_rating });
    } finally {
      update('study', { marking: false });
    }
  }
  update('study', { shown: true });
  sendCard();
}

export async function rate(n: number): Promise<void> {
  const s = getState().study;
  if (!s?.card || !s.shown) return;
  await call('answer', { card: s.card.id, rating: n });
  update('study', { answered: (getState().study?.answered ?? 0) + 1 });
  await loadNext();
}

export function backToDecks(): void {
  setState({ screen: 'decks' });
  postToStudyFrame({ type: 'clear' });
  refresh();
}

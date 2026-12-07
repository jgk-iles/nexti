// Study: next card, show answer (marking a typed answer first), rate, and
// audio controls. The card itself lives in a sandboxed iframe (CardFrame);
// `study.message` is what it is sent, set only when it should change.
import { getState, setState, update, type CardMessage, type Study } from '../store';
import { call, notify } from '../tauri';
import type { CardView, MarkedView, SessionSummary } from '../types';
import { feedbackPrefs, reducedMotion } from '../feedback/prefs';
import { RUN_START, step } from '../feedback/run';
import { FIXED_ROOT, LADDER, finishChord, flourish, ratingSound, revealSound, verdictSound } from '../feedback/sound';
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
      since: Date.now(), verdict: null, run: RUN_START, runHistory: [], peak: false, motion: null, summary: null,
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
  update('study', { card, shown: false, typed: '', marked: null, suggested: null, verdict: null });
  sendCard();
  if (!card && s.answered > 0 && feedbackPrefs().finish) void loadSummary();
}

/** The end-of-session summary, with its chord. */
async function loadSummary(): Promise<void> {
  const s = getState().study;
  if (!s) return;
  try {
    const summary = await call<SessionSummary>('session_summary', { deck: s.deck, sinceMs: s.since });
    if (getState().study?.deck !== s.deck || getState().study?.card) return;
    update('study', { summary });
    finishChord();
  } catch { /* the plain "Done for now" stays */ }
}

/** The note the next sound is built on: the run ladder's rung, or a fixed root. */
function root(s: Study): number {
  return feedbackPrefs().run ? LADDER[s.run.rung] : FIXED_ROOT;
}

/** Undoing an answer also takes the run back to where it was. */
export function undoRun(): void {
  const s = getState().study;
  if (!s || !s.runHistory.length) return;
  update('study', { run: s.runHistory[s.runHistory.length - 1], runHistory: s.runHistory.slice(0, -1), summary: null });
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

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
      update('study', { marked: r.answer, suggested: r.suggested_rating, verdict: r.verdict });
      if (r.verdict) verdictSound(r.verdict, root(getState().study!));
    } finally {
      update('study', { marking: false });
    }
  }
  const now = getState().study!;
  if (!now.verdict) revealSound(root(now));
  update('study', { shown: true });
  sendCard();
}

export async function rate(n: number): Promise<void> {
  const s = getState().study;
  if (!s?.card || !s.shown || s.motion) return;
  ratingSound(n, root(s));
  const { run, peak } = step(s.run, n);
  const animate = !reducedMotion();
  update('study', { run, runHistory: [...s.runHistory, s.run], motion: animate ? 'out' : null });
  if (peak && feedbackPrefs().run) celebrateRun();
  try {
    // The card lifts away (120ms) while the answer is saved.
    await Promise.all([call('answer', { card: s.card.id, rating: n }), animate ? sleep(120) : null]);
  } catch (e) {
    update('study', { motion: null, run: s.run, runHistory: s.runHistory });
    throw e;
  }
  update('study', { answered: (getState().study?.answered ?? 0) + 1 });
  await loadNext();
  if (animate) {
    update('study', { motion: 'in' });
    requestAnimationFrame(() => requestAnimationFrame(() => update('study', { motion: null })));
  }
}

/** Ten in a row: a flourish, and the run dots bounce for a moment. */
function celebrateRun(): void {
  setTimeout(flourish, 260);
  update('study', { peak: true });
  setTimeout(() => { if (getState().study) update('study', { peak: false }); }, 1600);
}

export function backToDecks(): void {
  setState({ screen: 'decks' });
  postToStudyFrame({ type: 'clear' });
  refresh();
}

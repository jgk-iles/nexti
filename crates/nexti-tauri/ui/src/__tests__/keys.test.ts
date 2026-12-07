import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { handleKey, frameKey } from '../actions/keys';
import { headline, clampPos } from '../actions/proposals';
import { getState, resetState, setState } from '../store';
import type { DeckSummary, ProposalItem } from '../types';

const deck = (id: number, name: string): DeckSummary => ({
  id, name, depth: name.split('::').length - 1, counts: { new: 1, learning: 0, review: 0 },
});

describe('keys', () => {
  const calls: string[] = [];
  beforeEach(() => {
    resetState();
    calls.length = 0;
    mockIPC((cmd) => {
      calls.push(cmd);
      if (cmd === 'history') return [];
      if (cmd === 'browse') return { rows: [], total: 0 };
      return null;
    });
    window.requestAnimationFrame = (f) => { f(0); return 0; };
  });
  afterEach(clearMocks);

  it('moves and folds in the deck list', () => {
    setState({ decks: [deck(1, 'A'), deck(2, 'A::B'), deck(3, 'C')], collapsed: new Set([1]) });
    handleKey(frameKey('j', false));
    expect(getState().selected).toBe(2); // A::B is folded away
    handleKey(frameKey('k', false));
    handleKey(frameKey('ArrowRight', false));
    expect(getState().collapsed.has(1)).toBe(false);
    handleKey(frameKey('ArrowRight', false));
    expect(getState().selected).toBe(1);
    handleKey(frameKey('ArrowLeft', false));
    expect(getState().selected).toBe(0);
  });

  it('switches screens', () => {
    handleKey(frameKey('y', false));
    expect(getState().screen).toBe('history');
    expect(calls).toContain('history');
    handleKey(frameKey('Escape', false));
    expect(getState().screen).toBe('decks');
    handleKey(frameKey('b', false));
    expect(getState().screen).toBe('browse');
  });

  it('flips and moves on the proposals screen', () => {
    const item = (index: number): ProposalItem => ({
      index, kind: 'add_note', summary: 's', fields: [{ name: 'Front', value: `<b>q${index}</b>` }], tags: [], cards: 1, preview: null,
    });
    setState({ screen: 'proposals', proposals: [{ id: 'p', who: 'Claude', when: '', summary: [], items: [item(0), item(1)], actor: null, auto: false }] });
    handleKey(frameKey('j', false));
    expect(getState().reviewPos).toBe(1);
    handleKey(frameKey(' ', false));
    expect(getState().reviewBack).toBe(false);
    expect(headline(item(0))).toBe('q0');
    expect(clampPos(5, 2)).toBe(1);
  });
});

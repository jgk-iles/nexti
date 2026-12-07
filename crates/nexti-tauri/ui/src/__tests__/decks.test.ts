import { beforeEach, describe, expect, it } from 'vitest';
import { hasChildren, parentOf, revealed, studyTarget, toggleFold, visibleDecks } from '../actions/decks';
import { getState, resetState, setState } from '../store';
import type { DeckSummary } from '../types';

const deck = (id: number, name: string, n = 0): DeckSummary => ({
  id, name, depth: name.split('::').length - 1, counts: { new: n, learning: 0, review: 0 },
});
const decks = [deck(1, 'A'), deck(2, 'A::B'), deck(3, 'A::B::C', 2), deck(4, 'D', 1)];

describe('deck tree', () => {
  beforeEach(resetState);

  it('hides subdecks of folded parents', () => {
    expect(visibleDecks(decks, new Set())).toEqual([0, 1, 2, 3]);
    expect(visibleDecks(decks, new Set([1]))).toEqual([0, 3]);
    expect(visibleDecks(decks, new Set([2]))).toEqual([0, 1, 3]);
  });

  it('knows parents and children', () => {
    expect(hasChildren(decks, 0)).toBe(true);
    expect(hasChildren(decks, 2)).toBe(false);
    expect(parentOf(decks, 2)).toBe(1);
    expect(parentOf(decks, 3)).toBe(null);
  });

  it('moves the selection out of a folded subtree', () => {
    expect(revealed(decks, new Set([1]), 2)).toBe(0);
    setState({ decks, selected: 2 });
    toggleFold(1);
    expect(getState().selected).toBe(0);
    expect(getState().collapsed.has(1)).toBe(true);
  });

  it('studies the selected deck, else the first visible one with cards', () => {
    expect(studyTarget(decks, new Set(), 2)?.id).toBe(3);
    expect(studyTarget(decks, new Set([1]), 0)?.id).toBe(4);
  });
});

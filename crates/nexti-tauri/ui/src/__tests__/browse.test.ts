import { describe, expect, it } from 'vitest';
import { dueText, sortRows } from '../actions/browse';
import type { BrowseRow } from '../types';

const row = (card: number, sort_field: string, extra: Partial<BrowseRow> = {}): BrowseRow => ({
  card, note: String(card), sort_field, card_name: 'Card 1', deck: 'D', due: null, state: 'review', queue: 'active',
  interval_days: 1, difficulty: null, tags: [], ...extra,
});

describe('browse', () => {
  it('sorts by a column and keeps the focused row focused', () => {
    const rows = [row(1, 'b'), row(2, 'C'), row(3, 'a')];
    const asc = sortRows({ rows, focus: 0, sort: { key: 'sort_field', dir: 1 } });
    expect(asc.rows.map((r) => r.card)).toEqual([3, 1, 2]);
    expect(asc.focus).toBe(1);
    const desc = sortRows({ rows, focus: 0, sort: { key: 'sort_field', dir: -1 } });
    expect(desc.rows.map((r) => r.card)).toEqual([2, 1, 3]);
  });

  it('puts new cards last when sorting by due', () => {
    const rows = [row(1, 'x', { state: 'new' }), row(2, 'y', { due: '2030-01-01T00:00:00Z' })];
    expect(sortRows({ rows, focus: -1, sort: { key: 'due', dir: 1 } }).rows.map((r) => r.card)).toEqual([2, 1]);
  });

  it('describes when a card is due', () => {
    expect(dueText(row(1, 'x', { queue: 'suspended' }))).toBe('suspended');
    expect(dueText(row(1, 'x', { state: 'new' }))).toBe('new');
    expect(dueText(row(1, 'x', { due: new Date(Date.now() - 1000).toISOString() }))).toBe('today');
    expect(dueText(row(1, 'x', { due: new Date(Date.now() + 86400000).toISOString() }))).toBe('tomorrow');
  });
});

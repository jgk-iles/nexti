import { describe, expect, it, vi } from 'vitest';
vi.mock('../tauri', () => ({ call: vi.fn(), invoke: vi.fn(), notify: vi.fn() }));
import { editFrom, freshName, moved } from '../actions/noteTypes';

describe('note type editor helpers', () => {
  it('starts from an edit that keeps everything', () => {
    const e = editFrom({
      name: 'Basic', cloze: false, notes: 3, css: '.card {}',
      fields: [{ name: 'Front', description: '', sticky: false }, { name: 'Back', description: 'answer', sticky: true }],
      templates: [{ name: 'Card 1', front: '{{Front}}', back: '{{Back}}', cards: 3 }],
    });
    expect(e.fields.map((f) => f.from)).toEqual(['Front', 'Back']);
    expect(e.fields[1]).toMatchObject({ description: 'answer', sticky: true });
    expect(e.templates[0].from).toBe('Card 1');
  });
  it('names new items without clashing', () => {
    expect(freshName('Field', ['Front', 'Back'])).toBe('Field 3');
    expect(freshName('Card', ['Card 1', 'card 2'])).toBe('Card 3');
  });
  it('moves items within bounds', () => {
    expect(moved([1, 2, 3], 0, 1)).toEqual([2, 1, 3]);
    expect(moved([1, 2, 3], 0, -1)).toEqual([1, 2, 3]);
  });
});

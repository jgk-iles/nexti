import { describe, expect, it } from 'vitest';
import { RUN_START, step } from '../feedback/run';

describe('run ladder', () => {
  it('climbs on Good and Easy, holds on Hard, resets on Again', () => {
    let r = step(RUN_START, 3).run;
    r = step(r, 4).run;
    expect(r.rung).toBe(2);
    r = step(r, 2).run;
    expect(r.rung).toBe(2);
    r = step(r, 1).run;
    expect(r).toEqual({ rung: 0, best: 2, streak: 0 });
  });

  it('peaks at ten in a row and starts the climb again', () => {
    let r = RUN_START;
    let peaks = 0;
    for (let i = 0; i < 25; i++) {
      const out = step(r, 3);
      r = out.run;
      if (out.peak) peaks++;
    }
    expect(peaks).toBe(2);
    expect(r.rung).toBe(5);
    expect(r.best).toBe(25);
  });
});

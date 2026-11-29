import { describe, expect, it } from 'vitest';
import { breakdownParts } from './breakdown';

const b = {
  sampled: 2,
  avg_ms: 200,
  db_ms: 100,
  http_ms: 50,
  cache_ms: 0,
  template_ms: 10,
  app_ms: 40,
};

describe('breakdownParts', () => {
  it('lists the parts with time, the biggest first, each with its share of the call', () => {
    expect(breakdownParts(b)).toEqual([
      { part: 'db', ms: 100, share: 0.5 },
      { part: 'http', ms: 50, share: 0.25 },
      { part: 'app', ms: 40, share: 0.2 },
      { part: 'template', ms: 10, share: 0.05 },
    ]);
  });

  it('shares the measured time when parts run at once, so the shares add up to one', () => {
    const parallel = {
      ...b,
      avg_ms: 100,
      db_ms: 60,
      http_ms: 60,
      template_ms: 0,
      app_ms: 30,
    };
    const parts = breakdownParts(parallel);
    expect(parts.map((p) => p.ms)).toEqual([60, 60, 30]);
    expect(parts.reduce((sum, p) => sum + p.share, 0)).toBeCloseTo(1);
    expect(parts[2].share).toBeCloseTo(0.2);
  });

  it('has no parts with nothing sampled', () => {
    expect(
      breakdownParts({
        ...b,
        sampled: 0,
        avg_ms: 0,
        db_ms: 0,
        http_ms: 0,
        template_ms: 0,
        app_ms: 0,
      }),
    ).toEqual([]);
  });
});

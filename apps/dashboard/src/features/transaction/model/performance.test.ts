import type { PerformanceFigures, TimeByCategory } from '@rustrak/client';
import { describe, expect, it } from 'vitest';
import {
  breakdownSeries,
  categoryShares,
  headline,
  queryHref,
} from './performance';

const figures = (over: Partial<PerformanceFigures>): PerformanceFigures => ({
  count: 0,
  failures: 0,
  per_minute: 0,
  p50_ms: 0,
  p95_ms: 0,
  avg_ms: 0,
  total_ms: 0,
  ...over,
});

const time = (over: Partial<TimeByCategory>): TimeByCategory => ({
  database_ms: 0,
  http_ms: 0,
  cache_ms: 0,
  view_ms: 0,
  other_ms: 0,
  ...over,
});

describe('headline', () => {
  it('pairs each figure with the window before', () => {
    const pairs = headline({
      current: figures({ count: 10, failures: 1, per_minute: 2, p95_ms: 300 }),
      previous: figures({ count: 4, per_minute: 1, p95_ms: 200 }),
      points: [],
    });
    expect(pairs.throughput).toEqual({ current: 2, previous: 1 });
    expect(pairs.p95).toEqual({ current: 300, previous: 200 });
    expect(pairs.failureRate).toEqual({ current: 0.1, previous: 0 });
  });

  it('compares no percentile with an empty window, and nothing with none', () => {
    const empty = headline({
      current: figures({ count: 3, p50_ms: 80 }),
      previous: figures({}),
      points: [],
    });
    expect(empty.p50.previous).toBeNull();
    expect(empty.throughput.previous).toBe(0);
    const none = headline({
      current: figures({}),
      previous: null,
      points: [],
    });
    expect(none.throughput.previous).toBeNull();
    // A window with no transaction failed none of them.
    expect(none.failureRate.current).toBe(0);
  });
});

describe('breakdownSeries', () => {
  it('draws the average transaction per bucket, and a gap for none', () => {
    const [busy, idle] = breakdownSeries([
      {
        bucket: '2026-11-28T10:00:00Z',
        count: 4,
        time: time({ database_ms: 400, other_ms: 200 }),
      },
      { bucket: '2026-11-28T11:00:00Z', count: 0, time: time({}) },
    ]);
    expect(busy.t).toBe(Date.parse('2026-11-28T10:00:00Z'));
    expect(busy.database_ms).toBe(100);
    expect(busy.other_ms).toBe(50);
    expect(idle.database_ms).toBeNull();
  });
});

describe('categoryShares', () => {
  it('splits the time, and nothing into zeros', () => {
    const shares = categoryShares(time({ database_ms: 30, other_ms: 70 }));
    expect(shares.database_ms).toBeCloseTo(0.3);
    expect(shares.http_ms).toBe(0);
    expect(categoryShares(time({})).other_ms).toBe(0);
  });
});

describe('queryHref', () => {
  it('keeps the window and the environment', () => {
    expect(
      queryHref(3, '0000000000000000', { period: '7d', environment: 'prod' }),
    ).toBe(
      '/projects/3/performance/queries/0000000000000000?period=7d&environment=prod',
    );
    expect(queryHref(3, 'ab')).toBe('/projects/3/performance/queries/ab');
  });
});

import { describe, expect, it } from 'vitest';
import { change, kindParam } from './overview';

describe('change', () => {
  it('is relative for a figure, and worse when latency grows', () => {
    expect(change('latency', 120, 100)).toEqual({ delta: 0.2, worse: true });
    expect(change('latency', 80, 100)).toEqual({ delta: -0.2, worse: false });
  });

  it('is in points for the failure rate', () => {
    const c = change('failures', 0.05, 0.02);
    expect(c?.delta).toBeCloseTo(0.03);
    expect(c?.worse).toBe(true);
  });

  it('never calls more or fewer calls worse', () => {
    expect(change('calls', 10, 100)?.worse).toBe(false);
    expect(change('calls', 1000, 100)?.worse).toBe(false);
  });

  it('calls a small move noise, not worse', () => {
    expect(change('latency', 105, 100)?.worse).toBe(false);
    expect(change('failures', 0.025, 0.02)?.worse).toBe(false);
  });

  it('has nothing to compare with when the window before was empty', () => {
    expect(change('latency', 100, null)).toBeNull();
    expect(change('failures', 0.1, null)).toBeNull();
  });

  it('compares a failure rate with a window that had none', () => {
    expect(change('failures', 0.05, 0)).toEqual({ delta: 0.05, worse: true });
  });
});

describe('kindParam', () => {
  it('keeps web and jobs, and leaves all and anything else out of the URL', () => {
    expect(kindParam('web')).toBe('web');
    expect(kindParam('jobs')).toBe('jobs');
    expect(kindParam('all')).toBeUndefined();
    expect(kindParam('queues')).toBeUndefined();
    expect(kindParam(undefined)).toBeUndefined();
  });
});

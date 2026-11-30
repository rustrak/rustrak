import { describe, expect, it } from 'vitest';
import { queryHref, viewParam } from './queries';

describe('queryHref', () => {
  it('opens the query in the window and environment it was read in', () => {
    expect(
      queryHref(3, '0123456789abcdef', {
        period: '7d',
        environment: 'production',
      }),
    ).toBe(
      '/projects/3/performance/queries/0123456789abcdef?period=7d&environment=production',
    );
    expect(queryHref(3, '0123456789abcdef')).toBe(
      '/projects/3/performance/queries/0123456789abcdef',
    );
  });
});

describe('viewParam', () => {
  it('keeps queries, and leaves the overview and anything else out of the URL', () => {
    expect(viewParam('queries')).toBe('queries');
    expect(viewParam('overview')).toBeUndefined();
    expect(viewParam('spans')).toBeUndefined();
  });
});

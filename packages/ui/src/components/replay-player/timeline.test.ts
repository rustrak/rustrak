import { describe, expect, it } from 'vitest';
import {
  clusterMarks,
  clusterTone,
  formatClock,
  pageAt,
  pageSpans,
  urlPath,
} from './timeline';

const marks = (...times: number[]) => times.map((at) => ({ at }));

describe('clusterMarks', () => {
  it('joins the marks too close to tell apart, and only those', () => {
    const clusters = clusterMarks(marks(0, 5, 9, 50, 100), (at) => at, 10);
    expect(clusters.map((c) => c.marks.map((m) => m.at))).toEqual([
      [0, 5, 9],
      [50],
      [100],
    ]);
  });

  it('does not chain a busy stretch into one endless mark', () => {
    const clusters = clusterMarks(marks(0, 8, 16, 24), (at) => at, 10);
    expect(clusters.map((c) => c.marks.length)).toEqual([2, 2]);
  });

  it('puts a cluster where its first mark is', () => {
    const clusters = clusterMarks(marks(10, 12), (at) => at * 2, 10);
    expect(clusters.map((c) => c.x)).toEqual([20]);
  });
});

describe('clusterTone', () => {
  it('is the worst of what it holds', () => {
    expect(clusterTone([{}, { tone: 'warning' }, { tone: 'error' }])).toBe(
      'error',
    );
    expect(clusterTone([{ tone: 'warning' }, {}])).toBe('warning');
    expect(clusterTone([{}])).toBeUndefined();
  });
});

describe('pageSpans', () => {
  const pages = [
    { at: 0, url: '/' },
    { at: 40, url: '/cart' },
  ];

  it('runs each page until the next, and the last until the end', () => {
    expect(pageSpans(pages, 100).map(({ from, to }) => ({ from, to }))).toEqual(
      [
        { from: 0, to: 40 },
        { from: 40, to: 100 },
      ],
    );
  });

  it('is one piece when no page is known', () => {
    expect(pageSpans([], 100)).toMatchObject([{ from: 0, to: 100 }]);
  });
});

describe('pageAt', () => {
  const pages = [
    { at: 0, url: '/' },
    { at: 40, url: '/cart' },
  ];

  it('is the last page opened by then', () => {
    expect(pageAt(pages, 39)).toBe(0);
    expect(pageAt(pages, 40)).toBe(1);
    expect(pageAt(pages, 999)).toBe(1);
  });

  it('is the first one before any', () => {
    expect(pageAt([{ at: 10, url: '/' }], 0)).toBe(0);
  });
});

describe('formatClock', () => {
  it('reads seconds as a player does', () => {
    expect(formatClock(0)).toBe('0:00');
    expect(formatClock(65.9)).toBe('1:05');
    expect(formatClock(3725)).toBe('1:02:05');
  });
});

describe('urlPath', () => {
  it('drops the origin and keeps the rest', () => {
    expect(urlPath('https://example.com/a?b=1#c')).toBe('/a?b=1#c');
  });

  it('leaves a name that is not a URL as it is', () => {
    expect(urlPath('CartActivity')).toBe('CartActivity');
  });
});

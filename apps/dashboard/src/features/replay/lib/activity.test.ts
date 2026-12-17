import type { ReplayError } from '@rustrak/client';
import { describe, expect, it } from 'vitest';
import {
  activityItems,
  activityRows,
  itemTone,
  marked,
  pageVisits,
} from './activity';
import type { NetworkRequest, ReplayFrames } from './frames';

const request = (at: number, over: Partial<NetworkRequest> = {}) => ({
  at,
  op: 'resource.fetch',
  url: `https://shop.example.com/api/${at}`,
  method: 'GET',
  status: 200,
  duration: 10,
  ...over,
});

const frames = (over: Partial<ReplayFrames> = {}): ReplayFrames => ({
  breadcrumbs: [],
  console: [],
  network: [],
  pages: [],
  memory: [],
  options: [],
  ...over,
});

const error = (at: number): ReplayError => ({
  id: 'e1',
  issue_id: 'i1',
  level: 'error',
  calculated_type: 'TypeError',
  calculated_value: 'total is NaN',
  timestamp: new Date(at).toISOString(),
});

describe('pageVisits', () => {
  it('is one visit per page, however many times the recording names it', () => {
    const pages = [
      { at: 1000, url: '/cart' },
      { at: 1010, url: '/cart' },
      { at: 5000, url: '/pay' },
      { at: 9000, url: '/cart' },
    ];
    expect(pageVisits(pages, 1000)).toEqual([
      { at: 1000, url: '/cart' },
      { at: 5000, url: '/pay' },
      { at: 9000, url: '/cart' },
    ]);
  });

  it('starts with the recording, named by the replay when nothing else does', () => {
    expect(pageVisits([{ at: 1500, url: '' }], 1000, 'Home')).toEqual([
      { at: 1000, url: 'Home' },
    ]);
    expect(pageVisits([], 1000, '/first')).toEqual([
      { at: 1000, url: '/first' },
    ]);
  });
});

describe('activityItems', () => {
  it('is everything that happened in the order it did, without the page changes', () => {
    const items = activityItems(
      frames({
        breadcrumbs: [
          { at: 1, category: 'navigation', message: '/cart' },
          { at: 4, category: 'ui.click', message: 'button#pay' },
        ],
        console: [{ at: 3, level: 'warn', message: 'slow' }],
        network: [request(2)],
      }),
      [error(5)],
    );
    expect(items.map((i) => [i.at, i.kind])).toEqual([
      [2, 'network'],
      [3, 'console'],
      [4, 'action'],
      [5, 'error'],
    ]);
    expect(new Set(items.map((i) => i.key)).size).toBe(4);
  });
});

describe('itemTone', () => {
  it('colours what went wrong and nothing else', () => {
    const tones = activityItems(
      frames({
        breadcrumbs: [
          { at: 1, category: 'ui.click', message: '' },
          { at: 2, category: 'ui.deadClick', message: '' },
          { at: 3, category: 'ui.rageClick', message: '' },
        ],
        console: [
          { at: 4, level: 'log', message: '' },
          { at: 5, level: 'warn', message: '' },
          { at: 6, level: 'error', message: '' },
        ],
        network: [request(7), request(8, { status: 500 })],
      }),
      [error(9)],
    ).map(itemTone);
    expect(tones).toEqual([
      undefined,
      'warning',
      'error',
      undefined,
      'warning',
      'error',
      undefined,
      'error',
      'error',
    ]);
  });
});

describe('marked', () => {
  it('keeps what the timeline has room for: clicks, errors and failed requests', () => {
    const items = activityItems(
      frames({
        breadcrumbs: [
          { at: 1, category: 'ui.click', message: '' },
          { at: 2, category: 'ui.input', message: '' },
          { at: 3, category: 'device.battery', message: '' },
        ],
        console: [{ at: 4, level: 'error', message: '' }],
        network: [request(5), request(6, { status: 404 })],
      }),
      [error(7)],
    );
    expect(items.filter(marked).map((i) => i.at)).toEqual([1, 6, 7]);
  });
});

describe('activityRows', () => {
  const visits = [
    { at: 0, url: '/cart' },
    { at: 100, url: '/pay' },
  ];
  const items = activityItems(
    frames({
      breadcrumbs: [{ at: 10, category: 'ui.click', message: 'button#add' }],
      network: [
        request(20),
        request(30),
        request(40, { status: 500 }),
        request(50),
        request(120),
        request(130),
      ],
    }),
    [],
  );
  const shape = (rows: ReturnType<typeof activityRows>) =>
    rows.map((row) =>
      row.type === 'page'
        ? row.visit.url
        : row.type === 'requests'
          ? `${row.items.length} requests`
          : row.item.at,
    );

  it('groups by page and folds the runs of requests that went well', () => {
    expect(shape(activityRows(items, visits, 'all', ''))).toEqual([
      '/cart',
      10,
      '2 requests',
      40,
      50,
      '/pay',
      '2 requests',
    ]);
  });

  it('lists every request when asked for them, and drops the pages without any', () => {
    expect(shape(activityRows(items, visits, 'network', ''))).toEqual([
      '/cart',
      20,
      30,
      40,
      50,
      '/pay',
      120,
      130,
    ]);
    expect(shape(activityRows(items, visits, 'action', ''))).toEqual([
      '/cart',
      10,
    ]);
  });

  it('searches what each one says, whatever the case', () => {
    expect(shape(activityRows(items, visits, 'all', 'BUTTON#A'))).toEqual([
      '/cart',
      10,
    ]);
    expect(shape(activityRows(items, visits, 'all', '/api/12'))).toEqual([
      '/pay',
      120,
    ]);
  });
});

describe('a visit of very many things', () => {
  it('is listed whole', () => {
    const console = Array.from({ length: 200_000 }, (_, i) => ({
      at: i,
      level: 'info',
      message: 'tick',
    }));
    const items = activityItems(frames({ console }), []);
    const visits = [{ at: 0, url: '/' }];
    expect(activityRows(items, visits, 'all', '')).toHaveLength(200_001);
  });
});

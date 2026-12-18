import { describe, expect, it } from 'vitest';
import { indexAt, type Page, replayFrames } from './frames';
import { replayEvents } from './recording';

const pageAt = (pages: Page[], at: number) => pages[indexAt(pages, at)]?.url;

const T = 1_797_016_048_000;
const s = (ms: number) => (T + ms) / 1000;

// The custom events the browser SDK writes into a recording, as it writes
// them: breadcrumbs stamped in milliseconds, spans in seconds.
const crumb = (ms: number, payload: object) => ({
  type: 5,
  timestamp: T + ms,
  data: { tag: 'breadcrumb', payload: { timestamp: s(ms), ...payload } },
});
const span = (ms: number, end: number, payload: object) => ({
  type: 5,
  timestamp: s(ms),
  data: {
    tag: 'performanceSpan',
    payload: { startTimestamp: s(ms), endTimestamp: s(end), ...payload },
  },
});

const events = replayEvents([
  [
    { type: 4, timestamp: T, data: { href: 'https://shop.example.com/' } },
    { type: 2, timestamp: T, data: {} },
    span(0, 900, {
      op: 'navigation.navigate',
      description: 'https://shop.example.com/',
      data: { size: 5879 },
    }),
    crumb(1_000, { category: 'ui.click', message: 'button#buy' }),
    crumb(1_200, { category: 'ui.input', message: 'input[name="q"]' }),
    crumb(1_300, { category: 'ui.input', message: 'input[name="q"]' }),
    crumb(1_500, {
      category: 'console',
      level: 'warning',
      data: { arguments: ['deprecated', { id: 1 }] },
    }),
    span(2_000, 2_060, {
      op: 'resource.fetch',
      description: '/api/cart',
      data: { method: 'POST', statusCode: 500, response: { size: 963 } },
    }),
    span(2_100, 2_100, { op: 'paint', description: 'first-paint' }),
    span(3_000, 3_000, {
      op: 'navigation.push',
      description: 'https://shop.example.com/cart',
      data: {},
    }),
  ],
]);

describe('replayFrames', () => {
  const frames = replayFrames(events);

  it('lists what the user did, typing into one field once', () => {
    expect(
      frames.breadcrumbs.map((b) => [b.at - T, b.category, b.message]),
    ).toEqual([
      [0, 'navigation', 'https://shop.example.com/'],
      [1_000, 'ui.click', 'button#buy'],
      [1_200, 'ui.input', 'input[name="q"]'],
      [3_000, 'navigation', 'https://shop.example.com/cart'],
    ]);
  });

  it('keeps the console apart, its arguments as text', () => {
    expect(frames.console).toEqual([
      { at: T + 1_500, level: 'warning', message: 'deprecated {"id":1}' },
    ]);
  });

  it('lists the requests the page made, and not its paints', () => {
    expect(frames.network).toEqual([
      {
        at: T,
        op: 'navigation.navigate',
        url: 'https://shop.example.com/',
        method: 'GET',
        status: undefined,
        duration: 900,
        size: 5879,
      },
      {
        at: T + 2_000,
        op: 'resource.fetch',
        url: '/api/cart',
        method: 'POST',
        status: 500,
        duration: 60,
        size: 963,
        response: { size: 963, headers: {}, warnings: [] },
      },
    ]);
  });

  it('knows which page was on screen at any moment', () => {
    expect(pageAt(frames.pages, T + 500)).toBe('https://shop.example.com/');
    expect(pageAt(frames.pages, T + 3_500)).toBe(
      'https://shop.example.com/cart',
    );
  });
});

describe('indexAt', () => {
  it('finds the last item already played', () => {
    const items = [{ at: 10 }, { at: 20 }, { at: 30 }];
    expect(indexAt(items, 5)).toBe(-1);
    expect(indexAt(items, 20)).toBe(1);
    expect(indexAt(items, 99)).toBe(2);
  });
});

describe('clicks nothing answered', () => {
  const slow = (ms: number, data: object) =>
    crumb(ms, {
      category: 'ui.slowClickDetected',
      message: 'button#pay',
      data: {
        node: { tagName: 'button' },
        endReason: 'timeout',
        timeAfterClickMs: 7000,
        clickCount: 1,
        ...data,
      },
    });

  it('reads a dead and a rage click as Sentry counts them, and no other', () => {
    const { breadcrumbs } = replayFrames(
      replayEvents([
        [
          slow(1_000, {}),
          slow(2_000, { clickCount: 5 }),
          slow(3_000, { endReason: 'mutation' }),
          slow(4_000, { timeAfterClickMs: 3000 }),
          slow(5_000, { node: { tagName: 'div' } }),
          crumb(6_000, { category: 'ui.multiClick', message: 'button#pay' }),
        ],
      ]),
    );

    expect(breadcrumbs).toEqual([
      { at: T + 1_000, category: 'ui.deadClick', message: 'button#pay' },
      { at: T + 2_000, category: 'ui.rageClick', message: 'button#pay' },
    ]);
  });
});

describe('what a request carried', () => {
  const frames = replayFrames(
    replayEvents([
      [
        span(0, 120, {
          op: 'resource.fetch',
          description: 'https://shop.example.com/api/pay?card=1',
          data: {
            method: 'POST',
            statusCode: 402,
            request: {
              size: 31,
              headers: { 'content-type': 'application/json' },
              body: { amount: 42 },
            },
            response: {
              size: 18,
              headers: {},
              body: 'Payment required',
              _meta: { warnings: ['TEXT_TRUNCATED'] },
            },
          },
        }),
        span(200, 260, {
          op: 'resource.xhr',
          description: 'https://cdn.example.com/x',
          data: {
            method: 'GET',
            statusCode: 200,
            request: { headers: {}, _meta: { warnings: ['URL_SKIPPED'] } },
            response: {
              size: 5,
              headers: {},
              _meta: { warnings: ['URL_SKIPPED'] },
            },
          },
        }),
      ],
    ]),
  );

  it('keeps the headers, bodies and warnings the SDK captured', () => {
    expect(frames.network[0]).toMatchObject({
      request: {
        size: 31,
        headers: { 'content-type': 'application/json' },
        body: { amount: 42 },
        warnings: [],
      },
      response: {
        size: 18,
        headers: {},
        body: 'Payment required',
        warnings: ['TEXT_TRUNCATED'],
      },
    });
  });

  it('says when the URL was not one the SDK captured details for', () => {
    expect(frames.network[1].request?.warnings).toEqual(['URL_SKIPPED']);
    expect(frames.network[1].response?.body).toBeUndefined();
  });
});

describe('memory', () => {
  const memory = (ms: number, used: number) =>
    span(ms, ms, {
      op: 'memory',
      description: 'memory',
      data: {
        memory: {
          jsHeapSizeLimit: 4_294_705_152,
          totalJSHeapSize: used * 2,
          usedJSHeapSize: used,
        },
      },
    });

  it('reads the used heap the SDK sampled at each flush', () => {
    const frames = replayFrames(
      replayEvents([[memory(5_000, 12_000_000), memory(10_000, 15_500_000)]]),
    );
    expect(frames.memory.map((m) => [m.at - T, m.used])).toEqual([
      [5_000, 12_000_000],
      [10_000, 15_500_000],
    ]);
    expect(frames.network).toEqual([]);
  });
});

describe('the SDK options', () => {
  it('reads the replay options the SDK recorded, as Sentry tags them', () => {
    const frames = replayFrames(
      replayEvents([
        [
          {
            type: 5,
            timestamp: T,
            data: {
              tag: 'options',
              payload: {
                sessionSampleRate: 0.1,
                maskAllText: true,
                networkDetailHasUrls: false,
              },
            },
          },
        ],
      ]),
    );
    expect(frames.options).toEqual([
      ['sdk.replay.maskAllText', 'true'],
      ['sdk.replay.networkDetailHasUrls', 'false'],
      ['sdk.replay.sessionSampleRate', '0.1'],
    ]);
  });
});

// A phone's recording: a video, and the breadcrumbs its SDKs convert.
describe('replayFrames of a mobile replay', () => {
  const mobile = replayFrames(
    replayEvents([
      [
        { type: 4, timestamp: T, data: { href: '', width: 4, height: 8 } },
        {
          type: 5,
          timestamp: T,
          data: {
            tag: 'video',
            payload: { segmentId: 0, duration: 9_000, width: 4, height: 8 },
          },
        },
        crumb(1_000, { category: 'navigation', data: { to: 'CartActivity' } }),
        crumb(2_000, {
          category: 'ui.tap',
          message: 'pay_button',
          data: { 'view.class': 'Button' },
        }),
        crumb(2_500, {
          category: 'ui.swipe',
          data: { 'view.id': 'carousel', direction: 'left' },
        }),
        crumb(2_600, { category: 'ui.lifecycle', data: { screen: 'Cart' } }),
        crumb(3_000, { category: 'app.background' }),
        crumb(3_500, {
          category: 'device.connectivity',
          data: { state: 'offline' },
        }),
        crumb(4_000, {
          category: 'device.battery',
          data: { level: 41.6, charging: false },
        }),
        crumb(4_500, {
          category: 'device.orientation',
          data: { position: 'landscape' },
        }),
        crumb(5_000, { category: 'anything.else', message: 'custom' }),
        span(6_000, 6_200, {
          op: 'resource.http',
          description: 'https://api.example.com/cart',
          data: { method: 'POST', statusCode: 201, responseBodySize: 512 },
        }),
      ],
    ]),
  );

  it('lists what the user and the device did', () => {
    expect(mobile.breadcrumbs.map((b) => [b.category, b.message])).toEqual([
      ['navigation', 'CartActivity'],
      ['ui.tap', 'pay_button'],
      ['ui.swipe', 'carousel'],
      ['app.background', ''],
      ['device.connectivity', 'offline'],
      ['device.battery', '42%'],
      ['device.orientation', 'landscape'],
    ]);
  });

  it('names the screen, once it is known', () => {
    expect(pageAt(mobile.pages, T + 500)).toBe('');
    expect(pageAt(mobile.pages, T + 1_500)).toBe('CartActivity');
  });

  it('reads the size of a response from where the mobile SDKs put it', () => {
    expect(mobile.network).toMatchObject([
      { method: 'POST', status: 201, size: 512, duration: 200 },
    ]);
  });
});

it('moves requests and memory with a recording whose clock was wrong', () => {
  const DAY = 86_400_000;
  const { network, memory } = replayFrames(
    replayEvents(
      [
        [
          {
            type: 4,
            timestamp: T,
            data: { href: 'https://shop.example.com/' },
          },
          span(1_000, 1_100, { op: 'resource.fetch', description: '/api' }),
          span(2_000, 2_000, {
            op: 'memory',
            data: { memory: { usedJSHeapSize: 10 } },
          }),
        ],
      ],
      { started_at: new Date(T + DAY).toISOString() },
    ),
  );
  expect(network).toMatchObject([{ at: T + DAY + 1_000, duration: 100 }]);
  expect(memory).toEqual([{ at: T + DAY + 2_000, used: 10 }]);
});

import { type RecordedEvent, videoSegments } from './recording';

/*
 * Besides rrweb's own events, the browser SDK writes its breadcrumbs and
 * performance spans into the recording as rrweb custom events (type 5). They
 * are what the panels beside the player list, read straight from the
 * recording: nothing is stored for them apart from it.
 */

/** Something the user did, or a page they reached. */
export interface Breadcrumb {
  at: number;
  /**
   * The SDK's category: `ui.click`, `ui.input`, `navigation`; and
   * `ui.deadClick`, `ui.rageClick` for the clicks nothing answered. A phone
   * has its own: `ui.tap`, `app.background`, `device.battery`...
   */
  category: string;
  message: string;
}

export interface ConsoleMessage {
  at: number;
  level: string;
  message: string;
}

export interface NetworkRequest {
  at: number;
  /** `navigation.navigate`, `resource.fetch`, `resource.img`... */
  op: string;
  url: string;
  method: string;
  status?: number;
  /** Milliseconds. */
  duration: number;
  size?: number;
  /** What was sent and what came back, as far as the SDK captured them. */
  request?: NetworkDetail;
  response?: NetworkDetail;
}

/**
 * One side of a request: the headers the SDK lets through, the body when
 * `networkDetailAllowUrls` names the URL, and the SDK's warnings about them
 * (`URL_SKIPPED`, `TEXT_TRUNCATED`, `BODY_PARSE_ERROR`...).
 */
export interface NetworkDetail {
  size?: number;
  headers: Record<string, string>;
  body?: unknown;
  warnings: string[];
}

/** The page's used JS heap, sampled by the SDK at each flush (Chromium). */
export interface MemorySample {
  at: number;
  /** Bytes. */
  used: number;
}

export interface Page {
  at: number;
  url: string;
}

export interface ReplayFrames {
  breadcrumbs: Breadcrumb[];
  console: ConsoleMessage[];
  network: NetworkRequest[];
  pages: Page[];
  memory: MemorySample[];
  /**
   * The replay options the SDK recorded, as Sentry's Tags tab lists them:
   * `sdk.replay.<option>`, sorted.
   */
  options: [string, string][];
}

type Payload = Record<string, unknown> & { data?: Record<string, unknown> };

/** Adds what a custom event of one tag says. */
type Reader = (frames: ReplayFrames, at: number, payload: Payload) => void;

const RRWEB_META = 4;
const RRWEB_CUSTOM = 5;

export function replayFrames(events: RecordedEvent[]): ReplayFrames {
  const frames: ReplayFrames = {
    breadcrumbs: [],
    console: [],
    network: [],
    pages: [],
    memory: [],
    options: [],
  };

  const mobile = videoSegments(events).length > 0;
  // What a phone shows has a name only once it moves to another screen.
  if (mobile) frames.pages.push({ at: events[0].timestamp, url: '' });
  const readers = new Map<string, Reader>([
    ['options', addOptions],
    ['breadcrumb', mobile ? addMobileBreadcrumb : addBreadcrumb],
    ['performanceSpan', addSpan],
  ]);
  for (const event of events) {
    const data = event.data as
      | { tag?: string; payload?: Payload; href?: string }
      | undefined;
    if (event.type === RRWEB_META && data?.href) {
      frames.pages.push({ at: event.timestamp, url: data.href });
    }
    if (event.type !== RRWEB_CUSTOM || !data?.payload) continue;
    readers.get(data.tag ?? '')?.(frames, event.timestamp, data.payload);
  }

  const byTime = (a: { at: number }, b: { at: number }) => a.at - b.at;
  frames.breadcrumbs.sort(byTime);
  frames.network.sort(byTime);
  frames.pages.sort(byTime);
  frames.memory.sort(byTime);
  return frames;
}

function addOptions(frames: ReplayFrames, _at: number, payload: Payload) {
  if (frames.options.length > 0) return;
  frames.options = Object.entries(payload)
    .filter(([key]) => key !== 'name' && key !== 'version')
    .map(([key, value]): [string, string] => [
      `sdk.replay.${key}`,
      typeof value === 'string' ? value : JSON.stringify(value),
    ])
    .sort(([a], [b]) => a.localeCompare(b));
}

function addBreadcrumb(frames: ReplayFrames, at: number, payload: Payload) {
  const category = String(payload.category ?? '');
  if (category === 'console') {
    frames.console.push({
      at,
      level: String(payload.level ?? 'log'),
      message: consoleText(payload),
    });
    return;
  }
  // The SDK's `navigation` breadcrumb repeats the `navigation.push` span,
  // which carries the whole URL.
  if (!category.startsWith('ui.')) return;
  const message = String(payload.message ?? '');
  if (category === 'ui.slowClickDetected') {
    const kind = unanswered(payload.data ?? {});
    if (kind) frames.breadcrumbs.push({ at, category: kind, message });
    return;
  }
  // A click repeated while the page answered: not something that failed.
  if (category === 'ui.multiClick') return;
  const last = frames.breadcrumbs.at(-1);
  // Typing is one input breadcrumb per keystroke batch: one row each time
  // the user moved to the field is what reads.
  if (
    category === 'ui.input' &&
    last?.category === category &&
    last.message === message
  ) {
    return;
  }
  frames.breadcrumbs.push({ at, category, message });
}

const ON_MOBILE = [
  'ui.tap',
  'ui.swipe',
  'ui.scroll',
  'app.foreground',
  'app.background',
  'device.connectivity',
  'device.battery',
  'device.orientation',
];

/** A breadcrumb as the Android and iOS SDKs convert theirs. */
function addMobileBreadcrumb(
  frames: ReplayFrames,
  at: number,
  payload: Payload,
) {
  const category = String(payload.category ?? '');
  const data = payload.data ?? {};
  if (category === 'navigation') {
    // Here it is the only trace of a new screen.
    if (typeof data.to !== 'string') return;
    frames.breadcrumbs.push({ at, category, message: data.to });
    frames.pages.push({ at, url: data.to });
  } else if (category === 'console') {
    addBreadcrumb(frames, at, payload);
  } else if (ON_MOBILE.includes(category)) {
    const message =
      category === 'device.battery'
        ? `${Math.round(Number(data.level) || 0)}%`
        : (payload.message ??
          data['view.id'] ??
          data['view.tag'] ??
          data['view.class'] ??
          data.state ??
          data.position);
    frames.breadcrumbs.push({ at, category, message: String(message ?? '') });
  }
}

/**
 * A slow click as Sentry counts it, the same rules the server stores it by:
 * a link, button or input with no change for 7 seconds is dead, and clicked
 * 5 times or more, rage. Anything else answered in the end.
 */
function unanswered(
  data: Record<string, unknown>,
): 'ui.deadClick' | 'ui.rageClick' | undefined {
  const tag = String(
    (data.node as { tagName?: string } | undefined)?.tagName ?? '',
  ).toLowerCase();
  const dead =
    data.endReason === 'timeout' &&
    ['a', 'button', 'input'].includes(tag) &&
    Number(data.timeAfterClickMs) >= 7000;
  if (!dead) return undefined;
  return Number(data.clickCount) >= 5 ? 'ui.rageClick' : 'ui.deadClick';
}

function addSpan(frames: ReplayFrames, _at: number, payload: Payload) {
  const op = String(payload.op ?? '');
  if (op === 'memory') {
    const used = (payload.data?.memory as { usedJSHeapSize?: unknown })
      ?.usedJSHeapSize;
    if (typeof used === 'number') {
      frames.memory.push({ at: Number(payload.startTimestamp) * 1000, used });
    }
    return;
  }
  const navigation = op.startsWith('navigation.');
  if (!navigation && !op.startsWith('resource.')) return;
  const url = String(payload.description ?? '');
  const start = Number(payload.startTimestamp) * 1000;
  if (navigation) {
    frames.breadcrumbs.push({
      at: start,
      category: 'navigation',
      message: url,
    });
    frames.pages.push({ at: start, url });
  }
  // A history push asks nothing of the network.
  if (op === 'navigation.push') return;
  const detail = payload.data ?? {};
  const response = detail.response as { size?: number } | undefined;
  frames.network.push({
    request: networkDetail(detail.request),
    response: networkDetail(detail.response),
    at: start,
    op,
    url,
    method: String(detail.method ?? 'GET'),
    status:
      typeof detail.statusCode === 'number' ? detail.statusCode : undefined,
    duration: Math.round(Number(payload.endTimestamp) * 1000 - start),
    size: [
      detail.size,
      response?.size,
      // The mobile SDKs' names for it.
      detail.responseBodySize,
      detail.responseContentLength,
    ].find((size) => typeof size === 'number'),
  });
}

function networkDetail(side: unknown): NetworkDetail | undefined {
  if (!side || typeof side !== 'object') return undefined;
  const { size, headers, body, _meta } = side as Record<string, unknown>;
  const warnings = (_meta as { warnings?: unknown } | undefined)?.warnings;
  return {
    size: typeof size === 'number' ? size : undefined,
    headers:
      headers && typeof headers === 'object'
        ? Object.fromEntries(
            Object.entries(headers).map(([k, v]) => [k, String(v)]),
          )
        : {},
    body,
    warnings: Array.isArray(warnings) ? warnings.map(String) : [],
  };
}

function consoleText(payload: Payload): string {
  if (typeof payload.message === 'string') return payload.message;
  const args = payload.data?.arguments;
  if (!Array.isArray(args)) return '';
  return args
    .map((a) => (typeof a === 'string' ? a : JSON.stringify(a)))
    .join(' ');
}

/** The index of the last item at or before `at`, or -1 for none yet. */
export function indexAt(items: { at: number }[], at: number): number {
  let lo = 0;
  let hi = items.length - 1;
  let found = -1;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    if (items[mid].at <= at) {
      found = mid;
      lo = mid + 1;
    } else {
      hi = mid - 1;
    }
  }
  return found;
}

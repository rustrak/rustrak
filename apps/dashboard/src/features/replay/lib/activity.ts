import type { ReplayError } from '@rustrak/client';
import type {
  Breadcrumb,
  ConsoleMessage,
  NetworkRequest,
  Page,
  ReplayFrames,
} from './frames';

/*
 * A replay as one story: what the user did, what broke, what was logged and
 * what was asked of the network, in the order it happened and under the page
 * it happened on. The list beside the player and the marks on its timeline
 * are both read from here, so a mark and its row are the same thing.
 */

export type ActivityKind = 'action' | 'error' | 'console' | 'network';

export type ActivityFilter = { kind: ActivityKind | 'all'; search: string };

export const NO_FILTER: ActivityFilter = { kind: 'all', search: '' };

/** One thing that happened, told apart from the rest by `key`. */
export type ActivityItem = { key: string; at: number } & (
  | { kind: 'action'; crumb: Breadcrumb }
  | { kind: 'error'; error: ReplayError }
  | { kind: 'console'; message: ConsoleMessage }
  | { kind: 'network'; request: NetworkRequest }
);

export type RequestItem = Extract<ActivityItem, { kind: 'network' }>;

/** A stay on one page or screen, until the next one. */
export type Visit = Page;

export type ActivityRow =
  | { type: 'page'; key: string; at: number; visit: Visit }
  | { type: 'item'; key: string; at: number; item: ActivityItem }
  /** Requests in a row that all went well, folded into one line. */
  | { type: 'requests'; key: string; at: number; items: RequestItem[] };

/**
 * The pages gone through, one entry per stay: the recording names the same
 * page more than once. The first starts with the recording, and takes the
 * name the replay itself has for it when the recording has none.
 */
export function pageVisits(
  pages: Page[],
  start: number,
  firstUrl = '',
): Visit[] {
  const visits: Visit[] = [];
  for (const page of pages.length > 0 ? pages : [{ at: start, url: '' }]) {
    const url = page.url || (visits.length === 0 ? firstUrl : '');
    if (visits.at(-1)?.url === url) continue;
    visits.push({ at: visits.length === 0 ? start : page.at, url });
  }
  return visits;
}

/** Everything that happened, in order. Page changes are the visits. */
export function activityItems(
  frames: ReplayFrames,
  errors: ReplayError[],
): ActivityItem[] {
  return [
    ...frames.breadcrumbs
      .filter((crumb) => crumb.category !== 'navigation')
      .map(
        (crumb, i): ActivityItem => ({
          key: `action-${i}`,
          at: crumb.at,
          kind: 'action',
          crumb,
        }),
      ),
    ...errors.map(
      (error): ActivityItem => ({
        key: `error-${error.id}`,
        at: Date.parse(error.timestamp),
        kind: 'error',
        error,
      }),
    ),
    ...frames.console.map(
      (message, i): ActivityItem => ({
        key: `console-${i}`,
        at: message.at,
        kind: 'console',
        message,
      }),
    ),
    ...frames.network.map(
      (request, i): ActivityItem => ({
        key: `network-${i}`,
        at: request.at,
        kind: 'network',
        request,
      }),
    ),
  ].sort((a, b) => a.at - b.at);
}

function failed(request: NetworkRequest): boolean {
  return request.status !== undefined && request.status >= 400;
}

/** Whether something went wrong: nothing else gets a colour. */
export function itemTone(item: ActivityItem): 'error' | 'warning' | undefined {
  switch (item.kind) {
    case 'error':
      return 'error';
    case 'network':
      return failed(item.request) ? 'error' : undefined;
    case 'console':
      if (item.message.level === 'error') return 'error';
      return item.message.level.startsWith('warn') ? 'warning' : undefined;
    case 'action':
      if (item.crumb.category === 'ui.rageClick') return 'error';
      return item.crumb.category === 'ui.deadClick' ? 'warning' : undefined;
  }
}

/** Typing, and what the phone did rather than its user. */
const UNMARKED = /^(ui\.input|app\.|device\.)/;

/** Whether the timeline marks it: clicks, errors and failed requests. */
export function marked(item: ActivityItem): boolean {
  switch (item.kind) {
    case 'error':
      return true;
    case 'action':
      return !UNMARKED.test(item.crumb.category);
    case 'network':
      return failed(item.request);
    case 'console':
      return false;
  }
}

/** What a search reads of an item. */
function itemText(item: ActivityItem): string {
  switch (item.kind) {
    case 'action':
      return item.crumb.message;
    case 'error':
      return `${item.error.calculated_type} ${item.error.calculated_value}`;
    case 'console':
      return item.message.message;
    case 'network': {
      const { method, status, url } = item.request;
      return `${method} ${status ?? ''} ${url}`;
    }
  }
}

/**
 * The rows of the list: the items of one kind, or of all, that the search
 * matches, each under its page. With nothing narrowed, runs of requests that
 * went well fold into one row, so a page load does not bury a click.
 */
export function activityRows(
  items: ActivityItem[],
  visits: Visit[],
  kind: ActivityKind | 'all',
  search: string,
): ActivityRow[] {
  const query = search.trim().toLowerCase();
  const narrowed = kind !== 'all' || query !== '';
  const shown = items.filter(
    (item) =>
      (kind === 'all' || item.kind === kind) &&
      itemText(item).toLowerCase().includes(query),
  );

  const rows: ActivityRow[] = [];
  let next = 0;
  visits.forEach((visit, i) => {
    const until = visits[i + 1]?.at ?? Number.POSITIVE_INFINITY;
    const first = next;
    while (next < shown.length && shown[next].at < until) next += 1;
    if (narrowed && next === first) return;
    rows.push({ type: 'page', key: `page-${i}`, at: visit.at, visit });
    const own = shown.slice(first, next);
    for (const row of narrowed ? own.map(itemRow) : foldRequests(own)) {
      rows.push(row);
    }
  });
  return rows;
}

function itemRow(item: ActivityItem): ActivityRow {
  return { type: 'item', key: item.key, at: item.at, item };
}

function foldRequests(items: ActivityItem[]): ActivityRow[] {
  const rows: ActivityRow[] = [];
  let run: RequestItem[] = [];
  const flush = () => {
    if (run.length > 1) {
      const { key, at } = run[0];
      rows.push({ type: 'requests', key: `run-${key}`, at, items: run });
    } else {
      rows.push(...run.map(itemRow));
    }
    run = [];
  };
  for (const item of items) {
    if (item.kind === 'network' && !failed(item.request)) {
      run.push(item);
    } else {
      flush();
      rows.push(itemRow(item));
    }
  }
  flush();
  return rows;
}

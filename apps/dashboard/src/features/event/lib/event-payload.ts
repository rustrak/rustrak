import {
  normalizeBreadcrumbs,
  normalizeThreads,
  parseEventData,
} from '@/features/event/lib/event-schema';
import type { ExceptionChain } from '@/features/event/lib/format-stack-trace';
import type { AttributeGroup } from '@/shared/lib/attributes';
import {
  META,
  type MetaTree,
  metaTreeAt,
  nodeOf,
  scrubbedIn,
} from '@/shared/lib/meta';

/**
 * An event's payload, parsed once, with the answer to "does this event have
 * anything to show in section X?" already worked out: a property of the
 * payload, not of the page.
 */
export function readEventPayload(eventData: Record<string, unknown>) {
  const parsed = annotated(eventData, parseEventData(eventData));
  const breadcrumbs = normalizeBreadcrumbs(parsed.breadcrumbs).map((crumb, i) =>
    withMeta(crumb, parsed.meta, [...listAt(eventData, 'breadcrumbs'), i]),
  );
  const threads = normalizeThreads(parsed.threads).map((thread, i) =>
    framesWithMeta(
      thread,
      metaTreeAt(parsed.meta, [...listAt(eventData, 'threads'), i]),
    ),
  );
  const tagsMeta = metaTreeAt(parsed.meta, ['tags']);
  // A tag taken out is kept, to read `<redacted>`; a `null` nothing took out
  // is not a tag.
  const rawTags = (eventData.tags ?? {}) as Record<string, unknown>;
  const tags = Object.fromEntries(
    Object.entries(parsed.tags ?? {}).filter(
      ([key]) =>
        rawTags[key] != null ||
        Boolean(nodeOf(metaTreeAt(tagsMeta, [key]))?.rem?.length),
    ),
  );
  const user = userEntries(eventData, parsed.user);
  const contextGroups: AttributeGroup[] = [
    ...(user.length > 0
      ? [{ id: 'user', name: 'user', attributes: user }]
      : []),
    ...Object.entries(parsed.contexts ?? {}).map(([name, context]) => ({
      id: `context:${name}`,
      name,
      attributes: Object.entries(context).map(([key, value]) => ({
        key,
        value,
        meta: metaTreeAt(eventData._meta, ['contexts', name, key]),
      })),
    })),
    ...(isNonEmpty(parsed.modules)
      ? [
          {
            id: 'modules',
            name: 'modules',
            attributes: Object.entries(parsed.modules)
              .sort(([a], [b]) => a.localeCompare(b))
              .map(([key, value]) => ({ key, value })),
          },
        ]
      : []),
  ];

  // A `threads` entry supersedes a bare `exception` view -- the same dispatch
  // Sentry's frontend uses. Crashes reported via threads carry their own
  // exception cross-linking, so the plain exception view would be a strictly
  // worse rendering of the same data.
  const hasThreads = threads.length > 0;

  return {
    ...parsed,
    breadcrumbs,
    threads,
    tags,
    tagsMeta,
    user,
    contextGroups,
    has: {
      threads: hasThreads,
      stackTrace: hasThreads || Boolean(parsed.exception?.values?.length),
      breadcrumbs: breadcrumbs.length > 0,
      contexts: Boolean(
        parsed.contexts && Object.keys(parsed.contexts).length > 0,
      ),
      modules: Boolean(
        parsed.modules && Object.keys(parsed.modules).length > 0,
      ),
      user: user.length > 0,
      tags: Object.keys(tags).length > 0,
    },
  };
}

/** The event's `_meta`, and its exceptions and their frames each with theirs. */
function annotated(
  eventData: Record<string, unknown>,
  parsed: ReturnType<typeof parseEventData>,
) {
  const meta = metaTreeAt(eventData, ['_meta']);
  const values = parsed.exception?.values?.map((value, i) =>
    framesWithMeta(
      withMeta(value, meta, ['exception', 'values', i]),
      metaTreeAt(meta, ['exception', 'values', i]),
    ),
  );
  const exception: ExceptionChain | undefined = values
    ? { ...parsed.exception, values }
    : parsed.exception;
  return { ...parsed, meta, exception };
}

/** Where a list that is either an array or `{ values }` keeps its items. */
function listAt(eventData: Record<string, unknown>, key: string) {
  return Array.isArray(eventData[key]) ? [key] : [key, 'values'];
}

/** `item` with what `_meta` recorded at `path`, when it recorded anything. */
function withMeta<T extends object>(
  item: T,
  meta: MetaTree | undefined,
  path: (string | number)[],
): T & { [META]?: MetaTree } {
  const own = metaTreeAt(meta, path);
  return own ? { ...item, [META]: own } : item;
}

/** The frames of `item`'s stack trace, each with its part of `tree`. */
function framesWithMeta<
  F extends object,
  T extends { stacktrace?: { frames?: F[] } },
>(
  item: T,
  tree: MetaTree | undefined,
): T & { stacktrace?: { frames?: (F & { [META]?: MetaTree })[] } } {
  const frames = item.stacktrace?.frames;
  if (!tree || !frames) return item;
  return {
    ...item,
    stacktrace: {
      ...item.stacktrace,
      frames: frames.map((frame, i) =>
        withMeta(frame, tree, ['stacktrace', 'frames', i]),
      ),
    },
  };
}

/**
 * Whether scrubbing changed something the Request section shows: the
 * body is not one of them.
 */
export function requestScrubbed(meta: MetaTree | undefined) {
  return [
    'method',
    'url',
    'query_string',
    'fragment',
    'data',
    'cookies',
    'headers',
    'env',
  ].some((key) => scrubbedIn(metaTreeAt(meta, [key])));
}

/** The keys Sentry's User card names; any other is listed as `data.<key>`. */
const KNOWN_USER_KEYS = new Set([
  'id',
  'email',
  'username',
  'ip_address',
  'name',
  'geo',
]);

/**
 * The User card's rows, as Sentry builds them: `user.data` flattened into
 * the user, then every key it does not name listed as `data.<key>`.
 */
function userEntries(
  eventData: Record<string, unknown>,
  user: Record<string, unknown> | undefined,
) {
  if (!user) return [];
  const { data, ...rest } = user;
  // An event stored before the server dropped a `data` that is not an
  // object, as Relay does, can still carry one: it has no keys to list.
  const custom =
    data !== null && typeof data === 'object' && !Array.isArray(data)
      ? data
      : {};
  // Where each came from, to find what scrubbing recorded for it.
  const entries = new Map<string, { value: unknown; path: string[] }>();
  for (const [key, value] of Object.entries(rest)) {
    entries.set(key, { value, path: ['user', key] });
  }
  for (const [key, value] of Object.entries(custom)) {
    entries.set(key, { value, path: ['user', 'data', key] });
  }
  return [...entries]
    .map(([key, { value, path }]) => ({
      key: KNOWN_USER_KEYS.has(key) ? key : `data.${key}`,
      value,
      meta: metaTreeAt(eventData._meta, path),
    }))
    .filter(
      ({ value, meta }) =>
        (value != null && value !== '') || Boolean(nodeOf(meta)?.rem?.length),
    );
}

/**
 * The exception type and the full message, split the way Sentry splits them.
 *
 * An issue title is `Type: value` when the SDK sent both; everything before
 * the first `: ` is the type, and a title with no colon is the type on its
 * own.
 */
export function splitIssueTitle(title: string, value?: string | null) {
  const colonIdx = title.indexOf(': ');
  return {
    type: colonIdx > 0 ? title.slice(0, colonIdx) : title,
    message: value || title,
  };
}

/** A payload record with at least one key. SDKs may send `null` for any of them. */
export function isNonEmpty<T extends object>(
  record: T | null | undefined,
): record is T {
  return record != null && Object.keys(record).length > 0;
}

/**
 * The rows of a name/value map an SDK sends as an object or, as Relay
 * stores headers, as `[name, value]` pairs; each with where its value sits,
 * to find what scrubbing recorded for it.
 */
export function keyValueRows(
  values: unknown,
): { key: string; value: unknown; at: (string | number)[] }[] {
  if (Array.isArray(values)) {
    return values.flatMap((pair, i) =>
      Array.isArray(pair) && pair.length === 2 && typeof pair[0] === 'string'
        ? [{ key: pair[0], value: pair[1], at: [i, 1] }]
        : [],
    );
  }
  if (values === null || typeof values !== 'object') return [];
  return Object.entries(values).map(([key, value]) => ({
    key,
    value,
    at: [key],
  }));
}

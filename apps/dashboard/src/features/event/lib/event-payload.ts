import {
  normalizeBreadcrumbs,
  normalizeThreads,
  parseEventData,
} from '@/features/event/lib/event-schema';
import type { AttributeGroup } from '@/shared/lib/attributes';

/**
 * An event's payload, parsed once, with the answer to "does this event have
 * anything to show in section X?" already worked out: a property of the
 * payload, not of the page.
 */
export function readEventPayload(eventData: Record<string, unknown>) {
  const parsed = parseEventData(eventData);
  const breadcrumbs = normalizeBreadcrumbs(parsed.breadcrumbs);
  const threads = normalizeThreads(parsed.threads);
  const tags = parsed.tags ?? {};
  const user = userEntries(parsed.user);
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
function userEntries(user: Record<string, unknown> | undefined) {
  if (!user) return [];
  const { data, ...rest } = user;
  // An event stored before the server dropped a `data` that is not an
  // object, as Relay does, can still carry one: it has no keys to list.
  const custom =
    data !== null && typeof data === 'object' && !Array.isArray(data)
      ? data
      : {};
  return Object.entries({ ...rest, ...custom })
    .filter(([, value]) => value != null && value !== '')
    .map(([key, value]) => ({
      key: KNOWN_USER_KEYS.has(key) ? key : `data.${key}`,
      value,
    }));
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

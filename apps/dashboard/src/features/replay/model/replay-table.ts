import type { ReplaysListData } from '@rustrak/client';
import type { DataTableQuery, FilterVariants } from '@rustrak/ui';

/** How one replay table query becomes one API request. */

/** How each filter reads in the `q` string. */
export const REPLAY_FILTER_VARIANTS: FilterVariants = {
  has: 'options',
  browser: 'options',
  os: 'options',
  release: 'options',
  environment: 'options',
  duration: 'range',
  errors: 'range',
  dead: 'range',
  rage: 'range',
};

type ListQuery = NonNullable<ReplaysListData['query']>;

/** Column id to the API's sort name. */
const SORTS: Record<string, NonNullable<ListQuery['sort']>> = {
  replay: 'started_at',
  os: 'os',
  browser: 'browser',
  duration: 'duration',
  dead: 'count_dead_clicks',
  rage: 'count_rage_clicks',
  errors: 'count_errors',
  activity: 'activity',
};

/** Filter id to its request parameters' name, for those that differ. */
const RANGES = {
  duration: 'duration',
  errors: 'errors',
  dead: 'dead_clicks',
  rage: 'rage_clicks',
} as const;
const LISTS = ['has', 'browser', 'os', 'release', 'environment'] as const;
const HAS = ['errors', 'dead_clicks', 'rage_clicks'];

/** A bound as the API takes it: these count things, so none is a fraction. */
function whole(bound: unknown, round: (n: number) => number): number | null {
  const n = typeof bound === 'number' ? round(bound) : Number.NaN;
  return Number.isSafeInteger(n) ? n : null;
}

function serverFilter(filter: DataTableQuery['filters'][number]) {
  const { id, value } = filter;
  if (!Array.isArray(value)) return [];
  if (Object.hasOwn(RANGES, id)) {
    const range = [whole(value[0], Math.ceil), whole(value[1], Math.floor)];
    return range.some((n) => n !== null) ? [{ id, value: range }] : [];
  }
  if (id !== 'has') return [filter];
  const known = value.filter((kind) => HAS.includes(kind));
  return known.length ? [{ id, value: known }] : [];
}

/**
 * A query as the API can answer it: its one sort, and the filters it reads.
 * Anything else would stay in the address unread.
 */
export function withServerQuery(query: DataTableQuery): DataTableQuery {
  const sort = query.sorting.find((s) => Object.hasOwn(SORTS, s.id));
  return {
    ...query,
    sorting: sort ? [sort] : [],
    filters: query.filters.flatMap(serverFilter),
  };
}

function range(name: string, [min, max]: unknown[]) {
  return {
    ...(min == null ? {} : { [`${name}_min`]: min }),
    ...(max == null ? {} : { [`${name}_max`]: max }),
  };
}

/** One table query as the list endpoint's parameters. */
export function replayListParams(query: DataTableQuery): ListQuery {
  const params: ListQuery = {
    page: query.pagination.pageIndex + 1,
    per_page: query.pagination.pageSize,
  };
  if (query.search) params.query = query.search;
  for (const { id, value } of query.filters) {
    if (!Array.isArray(value)) continue;
    if (Object.hasOwn(RANGES, id)) {
      Object.assign(params, range(RANGES[id as keyof typeof RANGES], value));
    }
    const list = LISTS.find((name) => name === id);
    if (list && value.length) params[list] = value.join(',');
  }
  const [sort] = withServerQuery(query).sorting;
  if (sort) {
    params.sort = SORTS[sort.id];
    params.order = sort.desc ? 'desc' : 'asc';
  }
  return params;
}

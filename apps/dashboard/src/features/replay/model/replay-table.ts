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

/** The one sort the API applies: any other would stay in the address unread. */
export function withServerSort(query: DataTableQuery): DataTableQuery {
  const sort = query.sorting.find((s) => Object.hasOwn(SORTS, s.id));
  return { ...query, sorting: sort ? [sort] : [] };
}

/** Filter id to its request parameters' name, for those that differ. */
const RANGES = {
  duration: 'duration',
  errors: 'errors',
  dead: 'dead_clicks',
  rage: 'rage_clicks',
} as const;
const LISTS = ['has', 'browser', 'os', 'release', 'environment'] as const;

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
  const [sort] = withServerSort(query).sorting;
  if (sort) {
    params.sort = SORTS[sort.id];
    params.order = sort.desc ? 'desc' : 'asc';
  }
  return params;
}

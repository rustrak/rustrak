/**
 * The performance page's address and the reads it makes, kept apart from
 * its components so a file holds components or helpers, not both.
 */
import type {
  PerformanceListQueriesData,
  TransactionsGetStatsData,
} from '@rustrak/client';
import type { FilterVariants } from '@rustrak/ui';
import { transactionQueries } from '@/features/transaction/api/queries';
import {
  TRANSACTION_KINDS,
  type TransactionKind,
} from '@/features/transaction/model/performance';
import {
  DEFAULT_PERIOD,
  type PerformancePeriod,
  performancePeriod,
  periodParam,
} from '@/shared/lib/period';
import { searchOneOf } from '@/shared/lib/search-params';
import {
  filterList,
  type TableSearch,
  tableSearch,
} from '@/shared/lib/table-search';

const PAGE_SIZE = 25;

/** How many rows each list of the overview shows. */
const TOP = 5;

/** `environment:` is the one key the bars take; the rest is the name. */
const VARIANTS: FilterVariants = { environment: 'options' };

type StatsSort = NonNullable<
  NonNullable<TransactionsGetStatsData['query']>['sort']
>;
const STATS_SORTS: StatsSort[] = ['time_spent', 'count', 'avg', 'failure_rate'];

type QueriesSort = NonNullable<
  NonNullable<PerformanceListQueriesData['query']>['sort']
>;
const QUERIES_SORTS: QueriesSort[] = ['impact', 'throughput', 'mean', 'max'];

/** The tabs the address names; the overview is the one it does not. */
const NAMED_VIEWS = ['endpoints', 'queries'] as const;
export type PerformanceView = 'overview' | (typeof NAMED_VIEWS)[number];

export interface PerformanceSearch extends TableSearch {
  view?: (typeof NAMED_VIEWS)[number];
  period?: PerformancePeriod;
  /** The overview's requests or jobs; both when absent. */
  kind?: TransactionKind;
}

/**
 * A table's codec over the page's one `q`: the API ranks by one known column,
 * always from the most down.
 */
function codec<S extends string>(sorts: S[], defaultSort: S) {
  const known = new Set<string>(sorts);
  return tableSearch({
    variants: VARIANTS,
    pageSize: PAGE_SIZE,
    normalise: (query) => ({
      ...query,
      sorting: query.sorting
        .filter((s) => known.has(s.id))
        .slice(0, 1)
        .map((s) => ({ ...s, desc: true })),
    }),
    // The ranking the tab is about, shown as the sort it is.
    defaultSort: { id: defaultSort, desc: true },
  });
}

export const endpointsTable = codec(STATS_SORTS, 'time_spent');
export const queriesTable = codec(QUERIES_SORTS, 'impact');

/** The open tab; an address made for the endpoint list opens the list. */
export function viewOf(search: PerformanceSearch): PerformanceView {
  if (search.view) return search.view;
  return isEndpointListAddress(search) ? 'endpoints' : 'overview';
}

/** The table codec the open tab reads `q`, `sort` and `page` with. */
export function tableOf(search: PerformanceSearch) {
  return viewOf(search) === 'queries' ? queriesTable : endpointsTable;
}

/**
 * The environments every tab is narrowed to, as the API reads them: the
 * bar's `environment:`, comma-separated.
 */
export function environmentOf(search: PerformanceSearch): string | undefined {
  return filterList(tableOf(search).read(search), 'environment');
}

/** The address as typed search; a saved view's text goes through it too. */
export function validatePerformanceSearch(
  search: Record<string, unknown>,
): PerformanceSearch {
  const view = searchOneOf(search.view, NAMED_VIEWS);
  return {
    ...(view === 'queries' ? queriesTable : endpointsTable).validate(search),
    view,
    period: performancePeriod(search.period),
    kind: searchOneOf(search.kind, TRANSACTION_KINDS),
  };
}

/**
 * An address made for the endpoint list before it had tabs (a link, a saved
 * view): a sort, a page or a search with no tab. It is the list's, and goes
 * there rather than to an overview that shows none of it.
 */
export function isEndpointListAddress(search: PerformanceSearch): boolean {
  return (
    search.view === undefined &&
    (search.sort !== undefined ||
      search.page !== undefined ||
      search.per !== undefined ||
      endpointsTable.read(search).search !== '')
  );
}

/**
 * The address with its tab named, for a change made on a list. A list
 * address with no tab is shown as it came, so a view saved before the tabs
 * still matches it; once its sort or its search is cleared, only the name
 * says it is the list's.
 */
export function withView(search: PerformanceSearch): PerformanceSearch {
  const view = viewOf(search);
  return { ...search, view: view === 'overview' ? undefined : view };
}

/**
 * Another tab, keeping the window and the environment: the search, the sort
 * and the page are the tab's own, and only the overview reads the kind.
 */
export function switchView(
  search: PerformanceSearch,
  view: PerformanceView,
): PerformanceSearch {
  const next = view === 'overview' ? undefined : view;
  const table = next === 'queries' ? queriesTable : endpointsTable;
  const { q } = table.write({
    ...table.read({}),
    filters: tableOf(search)
      .read(search)
      .filters.filter((f) => f.id === 'environment'),
  });
  return {
    view: next,
    period: search.period,
    kind: next ? undefined : search.kind,
    q,
  };
}

/** The address narrowed to the one `environment`, or to none. */
export function withEnvironment(
  search: PerformanceSearch,
  environment: string | undefined,
): PerformanceSearch {
  const table = tableOf(search);
  const query = table.read(search);
  const filters = query.filters.filter((f) => f.id !== 'environment');
  const { q } = table.write({
    ...query,
    filters: environment
      ? [...filters, { id: 'environment', value: [environment] }]
      : filters,
  });
  return { ...search, q, page: undefined };
}

/** A change of the overview's scope, one of its controls at a time. */
export interface ScopeChange {
  kind?: TransactionKind;
  environment?: string;
  period?: PerformancePeriod;
}

/** The address after a change of scope: the defaults left out. */
export function scopeChange(
  search: PerformanceSearch,
  change: ScopeChange,
): PerformanceSearch {
  if ('environment' in change) {
    return withEnvironment(search, change.environment);
  }
  if ('period' in change) {
    return { ...search, period: periodParam(change.period ?? DEFAULT_PERIOD) };
  }
  return { ...search, kind: change.kind };
}

/**
 * Every read of each tab for an address, built once for the loader and the
 * components so both name the same cache entries.
 */
export function performanceReads(projectId: number, search: PerformanceSearch) {
  const period = search.period ?? DEFAULT_PERIOD;
  const environment = environmentOf(search);
  const scope = { period, environment };
  const endpoints = endpointsTable.read(search);
  const queries = queriesTable.read(search);
  return {
    overview: transactionQueries.overview(projectId, {
      ...scope,
      kind: search.kind,
    }),
    breakdown: transactionQueries.breakdown(projectId, {
      ...scope,
      kind: search.kind,
    }),
    topWeb: transactionQueries.stats(projectId, {
      ...scope,
      kind: 'web',
      per_page: TOP,
    }),
    topJobs: transactionQueries.stats(projectId, {
      ...scope,
      kind: 'background',
      per_page: TOP,
    }),
    topQueries: transactionQueries.slowQueries(projectId, {
      ...scope,
      per_page: TOP,
    }),
    endpoints: transactionQueries.stats(projectId, {
      ...scope,
      query: endpoints.search || undefined,
      sort: endpoints.sorting[0]?.id as StatsSort,
      page: endpoints.pagination.pageIndex + 1,
      per_page: endpoints.pagination.pageSize,
    }),
    queries: transactionQueries.slowQueries(projectId, {
      ...scope,
      query: queries.search || undefined,
      sort: queries.sorting[0]?.id as QueriesSort,
      page: queries.pagination.pageIndex + 1,
      per_page: queries.pagination.pageSize,
    }),
  };
}

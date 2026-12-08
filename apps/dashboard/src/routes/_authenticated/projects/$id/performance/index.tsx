import type {
  ProjectResponse,
  TransactionsGetOverviewData,
  TransactionsGetStatsData,
  TransactionsGetStatsResponse,
  TransactionsListQueriesData,
  TransactionsListQueriesResponse,
} from '@rustrak/client';
import {
  type DataTableQuery,
  EmptyState,
  type FilterVariants,
  Page,
  PageHeader,
  Panel,
  PanelPlaceholder,
  Skeleton,
  Tab,
  TabList,
  Tabs,
} from '@rustrak/ui';
import { noop, useQuery, useSuspenseQuery } from '@tanstack/react-query';
import { createFileRoute, Navigate } from '@tanstack/react-router';
import { type ReactNode, useDeferredValue } from 'react';
import { projectQueries } from '@/features/project/api/queries';
import { savedViewQueries } from '@/features/saved-view/api/queries';
import { SavedViews } from '@/features/saved-view/ui/components/saved-views';
import { useEntryView } from '@/features/saved-view/ui/hooks/use-entry-view';
import { transactionQueries } from '@/features/transaction/api/queries';
import {
  endpointHref,
  windowHours,
} from '@/features/transaction/model/endpoints';
import {
  kindParam,
  type TransactionKind,
} from '@/features/transaction/model/overview';
import { queryHref, viewParam } from '@/features/transaction/model/queries';
import {
  CallsChart,
  LatencyChart,
} from '@/features/transaction/ui/components/endpoint-detail';
import { EndpointsTable } from '@/features/transaction/ui/components/endpoints-table';
import {
  KindSwitch,
  OverviewFigures,
} from '@/features/transaction/ui/components/overview';
import { QueriesTable } from '@/features/transaction/ui/components/queries-table';
import { TopQueries } from '@/features/transaction/ui/components/top-queries';
import { useTranslations } from '@/shared/i18n/use-translations';
import {
  lastPeriod,
  PERFORMANCE_PERIODS,
  type PerformancePeriod,
  performancePeriod,
} from '@/shared/lib/period';
import {
  filterList,
  pageBeyondEnd,
  type TableSearch,
  tableSearch,
} from '@/shared/lib/table-search';
import { PageLoading } from '@/shared/ui/components/page-loading';
import { PeriodFilter } from '@/shared/ui/components/period-filter';
import { QueryState } from '@/shared/ui/components/query-state';
import { useRouter } from '@/shared/ui/hooks/use-router';

const PAGE_SIZE = 25;
const TOP_QUERIES = 5;

/** `environment:` is the one key the bar takes; the rest is the name. */
const VARIANTS: FilterVariants = { environment: 'options' };

type StatsSort = NonNullable<
  NonNullable<TransactionsGetStatsData['query']>['sort']
>;
const SORTS: StatsSort[] = ['time_spent', 'count', 'avg', 'failure_rate'];
type QuerySort = NonNullable<
  NonNullable<TransactionsListQueriesData['query']>['sort']
>;
const QUERY_SORTS: QuerySort[] = ['time_spent', 'count', 'avg', 'max'];

interface PerformanceSearch extends TableSearch {
  period?: PerformancePeriod;
  kind?: TransactionKind;
  view?: 'queries';
}

const table = tableSearch({
  variants: VARIANTS,
  pageSize: PAGE_SIZE,
  // The API ranks by one known column, either way. The two tabs share the
  // address, so a sort either of them knows is kept.
  normalise: (query) => ({
    ...query,
    sorting: query.sorting
      .filter(
        (s) =>
          SORTS.includes(s.id as StatsSort) ||
          QUERY_SORTS.includes(s.id as QuerySort),
      )
      .slice(0, 1),
  }),
  // The ranking the page is about, shown as the sort it is.
  defaultSort: { id: 'time_spent', desc: true },
});

/**
 * Ascending only when asked, for a sort this tab knows: the API ranks largest
 * first by default, and an unknown sort falls back to its default ranking.
 */
function sortOrder(query: DataTableQuery, known: readonly string[]) {
  const [sort] = query.sorting;
  return sort && known.includes(sort.id) && !sort.desc
    ? ('asc' as const)
    : undefined;
}

function statsParams(
  search: PerformanceSearch,
): NonNullable<TransactionsGetStatsData['query']> {
  const query = table.read(search);
  return {
    environment: filterList(query, 'environment'),
    query: query.search || undefined,
    period: search.period ?? lastPeriod.read(performancePeriod),
    sort: SORTS.find((s) => s === query.sorting[0]?.id),
    order: sortOrder(query, SORTS),
    page: query.pagination.pageIndex + 1,
    per_page: query.pagination.pageSize,
    kind: search.kind,
  };
}

/** The overview reads the same window, environment and kind as the table. */
function overviewParams(
  search: PerformanceSearch,
): NonNullable<TransactionsGetOverviewData['query']> {
  return {
    environment: filterList(table.read(search), 'environment'),
    period: search.period ?? lastPeriod.read(performancePeriod),
    kind: search.kind,
  };
}

/** The queries tab reads the same window, environment and search. */
function queriesParams(
  search: PerformanceSearch,
): NonNullable<TransactionsListQueriesData['query']> {
  const query = table.read(search);
  return {
    environment: filterList(query, 'environment'),
    query: query.search || undefined,
    period: search.period ?? lastPeriod.read(performancePeriod),
    sort: QUERY_SORTS.find((s) => s === query.sorting[0]?.id),
    order: sortOrder(query, QUERY_SORTS),
    page: query.pagination.pageIndex + 1,
    per_page: query.pagination.pageSize,
  };
}

/** The overview's top queries: the same window and environments, five. */
function topQueriesParams(
  search: PerformanceSearch,
): NonNullable<TransactionsListQueriesData['query']> {
  return {
    environment: filterList(table.read(search), 'environment'),
    period: search.period ?? lastPeriod.read(performancePeriod),
    per_page: TOP_QUERIES,
  };
}

/** The address as typed search; a saved view's text goes through it too. */
function validatePerformanceSearch(
  search: Record<string, unknown>,
): PerformanceSearch {
  return {
    ...table.validate(search),
    period: performancePeriod(search.period),
    kind: kindParam(search.kind),
    view: viewParam(search.view),
  };
}

export const Route = createFileRoute(
  '/_authenticated/projects/$id/performance/',
)({
  validateSearch: validatePerformanceSearch,
  loaderDeps: ({ search }) => search,
  // Only the open tab's reads.
  loader: ({ context: { queryClient }, params, deps }) => {
    const projectId = params.id;
    if (deps.view === 'queries') {
      void queryClient
        .query(transactionQueries.queries(projectId, queriesParams(deps)))
        .catch(noop);
    } else {
      void queryClient
        .query(transactionQueries.stats(projectId, statsParams(deps)))
        .catch(noop);
      void queryClient
        .query(transactionQueries.overview(projectId, overviewParams(deps)))
        .catch(noop);
      void queryClient
        .query(transactionQueries.queries(projectId, topQueriesParams(deps)))
        .catch(noop);
    }
    void queryClient.query(projectQueries.environments(projectId)).catch(noop);
    void queryClient
      .query(savedViewQueries.list(projectId, 'performance'))
      .catch(noop);
  },
  pendingComponent: PerformanceLoading,
  component: PerformancePage,
});

/**
 * The project and the open tab's list are what the page waits for. The page
 * follows the address a beat behind: a new filter, window or page keeps the
 * rows on screen, dimmed, until the next page is in.
 */
function PerformancePage() {
  const { id: projectId } = Route.useParams();
  const live = Route.useSearch();
  const search = useDeferredValue(live);
  const { data: project } = useSuspenseQuery(projectQueries.detail(projectId));
  const entry = useEntryView(
    projectId,
    'performance',
    live,
    validatePerformanceSearch,
  );
  if (entry) {
    return (
      <Navigate
        to="/projects/$id/performance"
        params={{ id: projectId }}
        search={entry}
        replace
      />
    );
  }
  return search.view === 'queries' ? (
    <QueriesTab project={project} search={search} live={live} />
  ) : (
    <OverviewTab project={project} search={search} live={live} />
  );
}

function OverviewTab({
  project,
  search,
  live,
}: {
  project: ProjectResponse;
  search: PerformanceSearch;
  live: PerformanceSearch;
}) {
  const { id: projectId } = Route.useParams();
  const { data: page } = useSuspenseQuery(
    transactionQueries.stats(projectId, statsParams(search)),
  );
  const last = pageBeyondEnd(
    table.read(search).pagination.pageIndex + 1,
    page.total_pages,
  );
  if (search === live && last !== false) {
    return (
      <Navigate
        to="/projects/$id/performance"
        params={{ id: projectId }}
        search={{ ...search, page: last }}
        replace
      />
    );
  }
  return (
    <PerformanceScreen project={project} count={page.total_count}>
      <OverviewBody
        project={project}
        page={page}
        scope={search}
        loading={search !== live}
      />
    </PerformanceScreen>
  );
}

function QueriesTab({
  project,
  search,
  live,
}: {
  project: ProjectResponse;
  search: PerformanceSearch;
  live: PerformanceSearch;
}) {
  const { id: projectId } = Route.useParams();
  const { data: page } = useSuspenseQuery(
    transactionQueries.queries(projectId, queriesParams(search)),
  );
  const last = pageBeyondEnd(
    table.read(search).pagination.pageIndex + 1,
    page.total_pages,
  );
  if (search === live && last !== false) {
    return (
      <Navigate
        to="/projects/$id/performance"
        params={{ id: projectId }}
        search={{ ...search, page: last }}
        replace
      />
    );
  }
  return (
    <PerformanceScreen project={project} count={page.total_count}>
      <QueriesBody
        project={project}
        page={page}
        scope={search}
        loading={search !== live}
      />
    </PerformanceScreen>
  );
}

function PerformanceLoading() {
  const search = Route.useSearch();
  return (
    <PageLoading>
      <PerformanceScreen>
        {search.view === 'queries' ? (
          <QueriesBody loading={false} />
        ) : (
          <OverviewBody loading={false} />
        )}
      </PerformanceScreen>
    </PageLoading>
  );
}

/** The header, its tabs and the window, around the open tab. */
function PerformanceScreen({
  project,
  count,
  children,
}: {
  project?: ProjectResponse;
  /** The open tab's rows: endpoints or queries. */
  count?: number;
  children: ReactNode;
}) {
  const t = useTranslations('performance');
  const tPages = useTranslations('projectPages');
  const { id: projectId } = Route.useParams();
  const search = Route.useSearch();
  const navigate = Route.useNavigate();
  const period = search.period ?? lastPeriod.read(performancePeriod);
  const view = search.view ?? 'overview';

  return (
    <div className="flex h-full flex-col max-lg:overflow-y-auto">
      {project ? (
        <title>
          {tPages('performance.meta.title', { project: project.name })}
        </title>
      ) : null}
      <PageHeader
        title={tPages('performance.title')}
        summary={
          project && count !== undefined
            ? [
                project.name,
                view === 'queries'
                  ? t('queries.count', { count })
                  : t('count', { count }),
              ]
            : [<Skeleton key="summary" className="h-4 w-56" />]
        }
        tabs={
          <Tabs
            value={view}
            onValueChange={(next) =>
              navigate({
                search: (prev) => ({
                  ...prev,
                  view: viewParam(next),
                  page: undefined,
                  q: undefined,
                  sort: undefined,
                }),
              })
            }
          >
            <TabList>
              <Tab value="overview">{t('tabs.overview')}</Tab>
              <Tab value="queries">{t('tabs.queries')}</Tab>
            </TabList>
          </Tabs>
        }
        actions={
          <div className="flex flex-wrap items-center gap-2">
            {/* Web or jobs narrows transactions; a query runs in both. */}
            {view === 'overview' ? (
              <KindSwitch
                kind={search.kind ?? 'all'}
                onChange={(next) =>
                  navigate({
                    search: (prev) => ({
                      ...prev,
                      kind: kindParam(next),
                      page: undefined,
                    }),
                  })
                }
              />
            ) : null}
            <PeriodFilter
              choices={PERFORMANCE_PERIODS}
              period={period}
              onChange={(next) =>
                navigate({
                  search: (prev) => ({
                    ...prev,
                    period: next,
                    page: undefined,
                  }),
                })
              }
            />
            {project ? (
              <SavedViews
                projectId={projectId}
                page="performance"
                search={search}
                onApply={(next) =>
                  navigate({ search: validatePerformanceSearch(next) })
                }
              />
            ) : null}
          </div>
        }
      />
      {children}
    </div>
  );
}

/** What the bar can suggest: none while they load or when they fail. */
function useEnvironments(project?: ProjectResponse) {
  const { id: projectId } = Route.useParams();
  // The skeleton reads nothing: an observer that unmounts mid-flight cancels
  // the loader's request, and the page would ask again.
  return (
    useQuery({
      ...projectQueries.environments(projectId),
      enabled: !!project,
      subscribed: !!project,
    }).data ?? []
  );
}

function OverviewBody({
  project,
  page,
  scope,
  loading,
}: {
  project?: ProjectResponse;
  page?: TransactionsGetStatsResponse;
  /** The search the rows were read with: their links keep its scope. */
  scope?: PerformanceSearch;
  loading: boolean;
}) {
  const t = useTranslations('performance');
  const { id: projectId } = Route.useParams();
  const search = Route.useSearch();
  const navigate = Route.useNavigate();
  const query = table.read(search);
  const period = search.period ?? lastPeriod.read(performancePeriod);
  const shown = scope ?? search;
  const shownEnvironment = filterList(table.read(shown), 'environment');
  const overview = useQuery({
    ...transactionQueries.overview(projectId, overviewParams(search)),
    enabled: !!project,
    subscribed: !!project,
  });
  const topQueries = useQuery({
    ...transactionQueries.queries(projectId, topQueriesParams(search)),
    enabled: !!project,
    subscribed: !!project,
  });
  const environments = useEnvironments(project);
  const router = useRouter();

  const filtered =
    query.search !== '' || query.filters.length > 0 || !!search.kind;

  if (page?.total_count === 0 && !filtered && period === '90d') {
    return <NoTransactions />;
  }
  return (
    <Page className="max-lg:flex-none max-lg:overflow-visible">
      {/* The page scrolls: the figures and charts keep their height
          rather than shrinking to fit it. A grid, not a flex column: there
          the queries panel's `h-full` asks for the whole column's height
          and the figures shrink to make room. */}
      <div className="grid shrink-0 gap-4">
        <QueryState
          query={overview}
          placeholder={<PanelPlaceholder height={104} />}
          title={t('overview.title')}
        >
          {(data) => (
            <OverviewFigures
              overview={data}
              windowHours={windowHours(period) ?? 90 * 24}
            />
          )}
        </QueryState>
        <div className="grid gap-4 lg:grid-cols-2">
          <Panel title={t('detail.latency')} hint={t('overview.latencyHint')}>
            <QueryState
              query={overview}
              placeholder={<PanelPlaceholder height={220} />}
              title={t('detail.latency')}
            >
              {(data) => <LatencyChart points={data.series} />}
            </QueryState>
          </Panel>
          <Panel title={t('detail.calls')} hint={t('overview.callsHint')}>
            <QueryState
              query={overview}
              placeholder={<PanelPlaceholder height={220} />}
              title={t('detail.calls')}
            >
              {(data) => <CallsChart points={data.series} />}
            </QueryState>
          </Panel>
        </div>
        <Panel
          title={t('overview.topQueries.title')}
          hint={t('overview.topQueries.hint')}
          actions={
            <button
              type="button"
              onClick={() =>
                navigate({
                  // The environments and period stay; the endpoints' name
                  // search, sort and page are theirs, not the queries'.
                  search: (prev) => ({
                    ...prev,
                    ...table.apply(
                      (q) => ({
                        ...q,
                        search: '',
                        sorting: [],
                        pagination: { ...q.pagination, pageIndex: 0 },
                      }),
                      prev,
                    ),
                    view: 'queries',
                  }),
                })
              }
              className="text-fg-secondary text-meta hover:text-fg"
            >
              {t('overview.topQueries.viewAll')}
            </button>
          }
        >
          <QueryState
            query={topQueries}
            placeholder={<PanelPlaceholder height={180} />}
            title={t('overview.topQueries.title')}
          >
            {(data) => (
              <TopQueries
                queries={data.items}
                // Read with the live search, not the endpoints' deferred one.
                href={(row) =>
                  queryHref(projectId, row.group, {
                    period: search.period,
                    environment: filterList(table.read(search), 'environment'),
                  })
                }
              />
            )}
          </QueryState>
        </Panel>
      </div>
      <section className="flex min-h-96 flex-col gap-3">
        <h2 className="text-fg text-section">
          {t(`overview.ranking.${search.kind ?? 'all'}`)}
        </h2>
        <EndpointsTable
          page={page}
          query={query}
          loading={loading}
          environments={environments}
          onOpen={(row) =>
            router.push(
              endpointHref(
                projectId,
                { name: row.transaction_name, op: row.op },
                // The window the rows were read with, written out: the
                // endpoint page would read a missing one as the last pick.
                {
                  period: shown.period ?? lastPeriod.read(performancePeriod),
                  environment: shownEnvironment,
                },
              ),
            )
          }
          onQueryChange={(updater) =>
            navigate({
              search: (prev) => ({
                ...prev,
                ...table.apply(updater, prev),
              }),
            })
          }
          period={null}
        />
      </section>
    </Page>
  );
}

function QueriesBody({
  project,
  page,
  scope,
  loading,
}: {
  project?: ProjectResponse;
  page?: TransactionsListQueriesResponse;
  /** The search the rows were read with: their links keep its scope. */
  scope?: PerformanceSearch;
  loading: boolean;
}) {
  const { id: projectId } = Route.useParams();
  const search = Route.useSearch();
  const navigate = Route.useNavigate();
  const query = table.read(search);
  const environments = useEnvironments(project);
  const router = useRouter();
  return (
    <Page scroll={false}>
      <QueriesTable
        page={page}
        query={query}
        loading={loading}
        environments={environments}
        onOpen={(row) =>
          router.push(
            queryHref(projectId, row.group, {
              period:
                (scope ?? search).period ?? lastPeriod.read(performancePeriod),
              environment: filterList(
                table.read(scope ?? search),
                'environment',
              ),
            }),
          )
        }
        onQueryChange={(updater) =>
          navigate({
            search: (prev) => ({
              ...prev,
              ...table.apply(updater, prev),
            }),
          })
        }
      />
    </Page>
  );
}

/** Before any transaction arrives: what to turn on in the SDK. */
function NoTransactions() {
  const t = useTranslations('performance');
  return (
    <EmptyState
      title={t('empty.title')}
      description={t.rich('empty.description', {
        code: (chunks) => <code className="font-mono">{chunks}</code>,
      })}
    />
  );
}

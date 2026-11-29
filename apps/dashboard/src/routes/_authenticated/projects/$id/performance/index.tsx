import type {
  ProjectResponse,
  TransactionsGetOverviewData,
  TransactionsGetStatsData,
  TransactionsGetStatsResponse,
} from '@rustrak/client';
import {
  EmptyState,
  type FilterVariants,
  Page,
  PageHeader,
  Panel,
  PanelPlaceholder,
  Skeleton,
} from '@rustrak/ui';
import { noop, useQuery, useSuspenseQuery } from '@tanstack/react-query';
import { createFileRoute, Navigate } from '@tanstack/react-router';
import { useDeferredValue } from 'react';
import { useTranslations } from 'use-intl';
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
import {
  CallsChart,
  LatencyChart,
} from '@/features/transaction/ui/components/endpoint-detail';
import { EndpointsTable } from '@/features/transaction/ui/components/endpoints-table';
import {
  KindSwitch,
  OverviewFigures,
} from '@/features/transaction/ui/components/overview';
import {
  DEFAULT_PERIOD,
  PERFORMANCE_PERIODS,
  type PerformancePeriod,
  performancePeriod,
  periodParam,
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

/** `environment:` is the one key the bar takes; the rest is the name. */
const VARIANTS: FilterVariants = { environment: 'options' };

type StatsSort = NonNullable<
  NonNullable<TransactionsGetStatsData['query']>['sort']
>;
const SORTS: StatsSort[] = ['time_spent', 'count', 'avg', 'failure_rate'];

interface PerformanceSearch extends TableSearch {
  period?: PerformancePeriod;
  kind?: TransactionKind;
}

const table = tableSearch({
  variants: VARIANTS,
  pageSize: PAGE_SIZE,
  // The API ranks by one known column, always from the most down.
  normalise: (query) => ({
    ...query,
    sorting: query.sorting
      .filter((s) => SORTS.includes(s.id as StatsSort))
      .slice(0, 1)
      .map((s) => ({ ...s, desc: true })),
  }),
  // The ranking the page is about, shown as the sort it is.
  defaultSort: { id: 'time_spent', desc: true },
});

function statsParams(
  search: PerformanceSearch,
): NonNullable<TransactionsGetStatsData['query']> {
  const query = table.read(search);
  return {
    environment: filterList(query, 'environment'),
    query: query.search || undefined,
    period: search.period ?? DEFAULT_PERIOD,
    sort: query.sorting[0]?.id as StatsSort,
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
    period: search.period ?? DEFAULT_PERIOD,
    kind: search.kind,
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
  };
}

export const Route = createFileRoute(
  '/_authenticated/projects/$id/performance/',
)({
  validateSearch: validatePerformanceSearch,
  loaderDeps: ({ search }) => search,
  loader: ({ context: { queryClient }, params, deps }) => {
    const projectId = params.id;
    void queryClient
      .query(transactionQueries.stats(projectId, statsParams(deps)))
      .catch(noop);
    void queryClient
      .query(transactionQueries.overview(projectId, overviewParams(deps)))
      .catch(noop);
    void queryClient.query(projectQueries.environments(projectId)).catch(noop);
    void queryClient
      .query(savedViewQueries.list(projectId, 'performance'))
      .catch(noop);
  },
  pendingComponent: PerformanceLoading,
  component: PerformancePage,
});

/**
 * The page of endpoints and the project are what the page waits for. The
 * page follows the address a beat behind: a new filter, window or page keeps
 * the rows on screen, dimmed, until the next page is in.
 */
function PerformancePage() {
  const { id: projectId } = Route.useParams();
  const live = Route.useSearch();
  const search = useDeferredValue(live);
  const { data: project } = useSuspenseQuery(projectQueries.detail(projectId));
  const { data: page } = useSuspenseQuery(
    transactionQueries.stats(projectId, statsParams(search)),
  );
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
    <PerformanceScreen
      project={project}
      page={page}
      loading={search !== live}
    />
  );
}

function PerformanceLoading() {
  return (
    <PageLoading>
      <PerformanceScreen loading={false} />
    </PageLoading>
  );
}

function PerformanceScreen({
  project,
  page,
  loading,
}: {
  project?: ProjectResponse;
  page?: TransactionsGetStatsResponse;
  loading: boolean;
}) {
  const t = useTranslations('performance');
  const tPages = useTranslations('projectPages');
  const { id: projectId } = Route.useParams();
  const search = Route.useSearch();
  const navigate = Route.useNavigate();
  const query = table.read(search);
  const period = search.period ?? DEFAULT_PERIOD;
  const environment = filterList(query, 'environment');
  const overview = useQuery({
    ...transactionQueries.overview(projectId, overviewParams(search)),
    enabled: !!project,
    subscribed: !!project,
  });

  // What the bar can suggest: none while they load or when they fail.
  // The skeleton reads nothing: an observer that unmounts mid-flight cancels
  // the loader's request, and the page would ask again.
  const environments =
    useQuery({
      ...projectQueries.environments(projectId),
      enabled: !!project,
      subscribed: !!project,
    }).data ?? [];

  const router = useRouter();

  const filtered =
    query.search !== '' || query.filters.length > 0 || !!search.kind;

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
          project && page
            ? [project.name, t('count', { count: page.total_count })]
            : [<Skeleton key="summary" className="h-4 w-56" />]
        }
        actions={
          <div className="flex flex-wrap items-center gap-2">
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
            <PeriodFilter
              choices={PERFORMANCE_PERIODS}
              period={period}
              onChange={(next) =>
                navigate({
                  search: (prev) => ({
                    ...prev,
                    period: periodParam(next),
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

      {page?.total_count === 0 && !filtered && period === '90d' ? (
        <NoTransactions />
      ) : (
        <Page className="max-lg:flex-none max-lg:overflow-visible">
          {/* The page scrolls: the figures and charts keep their height
              rather than shrinking to fit it. */}
          <div className="flex shrink-0 flex-col gap-4">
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
              <Panel
                title={t('detail.latency')}
                hint={t('overview.latencyHint')}
              >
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
                    // The page's own period: the endpoint page reads a missing
                    // one as the default.
                    {
                      period: search.period,
                      environment,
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
      )}
    </div>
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

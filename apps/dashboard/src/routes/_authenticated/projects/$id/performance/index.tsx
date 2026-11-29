import type { ProjectResponse } from '@rustrak/client';
import {
  EmptyState,
  Page,
  PageHeader,
  Skeleton,
  Tab,
  TabList,
  Tabs,
} from '@rustrak/ui';
import { noop, useQuery, useSuspenseQuery } from '@tanstack/react-query';
import { createFileRoute, Navigate } from '@tanstack/react-router';
import { type ReactNode, useDeferredValue } from 'react';
import { useTranslations } from 'use-intl';
import { projectQueries } from '@/features/project/api/queries';
import { savedViewQueries } from '@/features/saved-view/api/queries';
import { SavedViews } from '@/features/saved-view/ui/components/saved-views';
import { useEntryView } from '@/features/saved-view/ui/hooks/use-entry-view';
import { endpointHref } from '@/features/transaction/model/endpoints';
import { queryHref } from '@/features/transaction/model/performance';
import { EndpointsTable } from '@/features/transaction/ui/components/endpoints-table';
import { SlowQueriesTable } from '@/features/transaction/ui/components/slow-queries-table';
import {
  DEFAULT_PERIOD,
  PERFORMANCE_PERIODS,
  periodParam,
} from '@/shared/lib/period';
import { pageBeyondEnd } from '@/shared/lib/table-search';
import { PageLoading } from '@/shared/ui/components/page-loading';
import { PeriodFilter } from '@/shared/ui/components/period-filter';
import { useRouter } from '@/shared/ui/hooks/use-router';
import { OverviewScopeBar, OverviewTab } from './-components/overview-tab';
import {
  endpointsTable,
  environmentOf,
  isEndpointListAddress,
  type PerformanceSearch,
  type PerformanceView,
  performanceReads,
  queriesTable,
  scopeChange,
  switchView,
  validatePerformanceSearch,
  viewOf,
} from './-components/reads';

/**
 * Performance, in three tabs: the overview (how the project is doing and
 * where its time goes), the endpoints ranked by the time they take, and the
 * database statements by shape. The environment and the window are the
 * page's and follow from one tab to the next.
 */
export const Route = createFileRoute(
  '/_authenticated/projects/$id/performance/',
)({
  validateSearch: validatePerformanceSearch,
  loaderDeps: ({ search }) => search,
  // Only the open tab's reads; none is waited on.
  loader: ({ context: { queryClient }, params, deps }) => {
    const projectId = params.id;
    const reads = performanceReads(projectId, deps);
    const view = viewOf(deps);
    if (view === 'overview') {
      void queryClient.query(reads.overview).catch(noop);
      void queryClient.query(reads.breakdown).catch(noop);
      void queryClient.query(reads.topWeb).catch(noop);
      void queryClient.query(reads.topJobs).catch(noop);
      void queryClient.query(reads.topQueries).catch(noop);
    }
    if (view === 'endpoints') {
      void queryClient.query(reads.endpoints).catch(noop);
    }
    if (view === 'queries') {
      void queryClient.query(reads.queries).catch(noop);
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
 * The project and the open tab's main read are what the page waits for. The
 * page follows the address a beat behind: a new filter, window or page keeps
 * what is on screen, dimmed, until the next is in.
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

  if (isEndpointListAddress(live)) {
    return (
      <Navigate
        to="/projects/$id/performance"
        params={{ id: projectId }}
        search={{ ...live, view: 'endpoints' }}
        replace
      />
    );
  }

  const view = viewOf(search);
  return (
    <PerformanceScreen project={project} search={search}>
      {view === 'endpoints' ? (
        <EndpointsTab search={search} loading={search !== live} />
      ) : view === 'queries' ? (
        <QueriesTab search={search} loading={search !== live} />
      ) : (
        <Overview search={search} loading={search !== live} />
      )}
    </PerformanceScreen>
  );
}

/** The same header and tabs, with the open tab's data still to come. */
function PerformanceLoading() {
  const { id: projectId } = Route.useParams();
  const search = Route.useSearch();
  const view = viewOf(search);
  const period = (
    <PeriodFilter
      choices={PERFORMANCE_PERIODS}
      period={search.period ?? DEFAULT_PERIOD}
      onChange={noop}
    />
  );
  return (
    <PageLoading>
      <PerformanceScreen>
        {view === 'overview' ? (
          <Page>
            <OverviewTab
              projectId={projectId}
              search={search}
              scopeBar={
                <OverviewScopeBar
                  projectId={projectId}
                  search={search}
                  environment={environmentOf(search)}
                  held
                  onChange={noop}
                />
              }
              onAllQueries={noop}
            />
          </Page>
        ) : (
          <Page scroll={false}>
            {view === 'queries' ? (
              <SlowQueriesTable
                query={queriesTable.read(search)}
                onQueryChange={noop}
                loading={false}
                onOpen={noop}
                environments={[]}
                period={period}
              />
            ) : (
              <EndpointsTable
                query={endpointsTable.read(search)}
                onQueryChange={noop}
                loading={false}
                onOpen={noop}
                environments={[]}
                period={period}
              />
            )}
          </Page>
        )}
      </PerformanceScreen>
    </PageLoading>
  );
}

/** The header with the tabs; the project's name once it is in. */
function PerformanceScreen({
  project,
  search: shown,
  children,
}: {
  project?: ProjectResponse;
  /** The address the tab is showing, once it shows one. */
  search?: PerformanceSearch;
  children: ReactNode;
}) {
  const t = useTranslations('performance');
  const tPages = useTranslations('projectPages');
  const { id: projectId } = Route.useParams();
  const search = Route.useSearch();
  const navigate = Route.useNavigate();
  // The list tabs' totals, from the reads their table already made.
  const reads = performanceReads(projectId, shown ?? search);
  const view = shown ? viewOf(shown) : undefined;
  const endpoints = useQuery({
    ...reads.endpoints,
    enabled: view === 'endpoints',
    subscribed: view === 'endpoints',
  }).data;
  const queries = useQuery({
    ...reads.queries,
    enabled: view === 'queries',
    subscribed: view === 'queries',
  }).data;
  const total =
    view === 'endpoints' && endpoints
      ? t('count', { count: endpoints.total_count })
      : view === 'queries' && queries
        ? t('queries.count', { count: queries.total_count })
        : null;

  return (
    <div className="flex h-full flex-col">
      {project ? (
        <title>
          {tPages('performance.meta.title', { project: project.name })}
        </title>
      ) : null}
      <PageHeader
        title={tPages('performance.title')}
        summary={
          project
            ? [project.name, total]
            : [<Skeleton key="summary" className="h-4 w-40" />]
        }
        tabs={
          <Tabs
            value={viewOf(search)}
            onValueChange={(next) =>
              navigate({
                search: (prev) => switchView(prev, next as PerformanceView),
              })
            }
          >
            <TabList>
              <Tab value="overview">{t('tabs.overview')}</Tab>
              <Tab value="endpoints">{t('tabs.endpoints')}</Tab>
              <Tab value="queries">{t('tabs.queries')}</Tab>
            </TabList>
          </Tabs>
        }
        actions={
          project ? (
            <SavedViews
              projectId={projectId}
              page="performance"
              search={search}
              onApply={(next) =>
                navigate({ search: validatePerformanceSearch(next) })
              }
            />
          ) : undefined
        }
      />
      {children}
    </div>
  );
}

/** The window's control beside a table's query bar. */
function TablePeriod({ search }: { search: PerformanceSearch }) {
  const navigate = Route.useNavigate();
  return (
    <PeriodFilter
      choices={PERFORMANCE_PERIODS}
      period={search.period ?? DEFAULT_PERIOD}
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
  );
}

/** The overview: its figures wait for their read, its panels do not. */
function Overview({
  search,
  loading,
}: {
  search: PerformanceSearch;
  loading: boolean;
}) {
  const { id: projectId } = Route.useParams();
  const live = Route.useSearch();
  const navigate = Route.useNavigate();
  const { data: overview } = useSuspenseQuery(
    performanceReads(projectId, search).overview,
  );

  if (isNothingYet(overview.current.count, search)) return <NoTransactions />;
  return (
    <Page>
      <OverviewTab
        projectId={projectId}
        search={search}
        overview={overview}
        loading={loading}
        onAllQueries={() =>
          navigate({ search: (prev) => switchView(prev, 'queries') })
        }
        scopeBar={
          <OverviewScopeBar
            projectId={projectId}
            search={live}
            environment={environmentOf(live)}
            onChange={(change) =>
              navigate({ search: (prev) => scopeChange(prev, change) })
            }
          />
        }
      />
    </Page>
  );
}

/** The endpoints, ranked by the time they take in all. */
function EndpointsTab({
  search,
  loading,
}: {
  search: PerformanceSearch;
  loading: boolean;
}) {
  const { id: projectId } = Route.useParams();
  const live = Route.useSearch();
  const navigate = Route.useNavigate();
  const router = useRouter();
  const reads = performanceReads(projectId, search);
  const { data: page } = useSuspenseQuery(reads.endpoints);
  const environments = useEnvironments(projectId);
  const query = endpointsTable.read(live);

  const last = pageBeyondEnd(
    endpointsTable.read(search).pagination.pageIndex + 1,
    page.total_pages,
  );
  if (search === live && last !== false) {
    return <PageAt search={search} page={last} />;
  }
  if (isNothingYet(page.total_count, search)) return <NoTransactions />;
  return (
    <Page scroll={false}>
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
              { period: search.period, environment: environmentOf(search) },
            ),
          )
        }
        onQueryChange={(updater) =>
          navigate({
            search: (prev) => ({
              ...prev,
              ...endpointsTable.apply(updater, prev),
            }),
          })
        }
        period={<TablePeriod search={live} />}
      />
    </Page>
  );
}

/** The database statements by shape, the most database time first. */
function QueriesTab({
  search,
  loading,
}: {
  search: PerformanceSearch;
  loading: boolean;
}) {
  const { id: projectId } = Route.useParams();
  const live = Route.useSearch();
  const navigate = Route.useNavigate();
  const router = useRouter();
  const reads = performanceReads(projectId, search);
  const { data: page } = useSuspenseQuery(reads.queries);
  const environments = useEnvironments(projectId);

  const last = pageBeyondEnd(
    queriesTable.read(search).pagination.pageIndex + 1,
    page.total_pages,
  );
  if (search === live && last !== false) {
    return <PageAt search={search} page={last} />;
  }
  return (
    <Page scroll={false}>
      <SlowQueriesTable
        page={page}
        query={queriesTable.read(live)}
        loading={loading}
        environments={environments}
        onOpen={(row) =>
          router.push(
            queryHref(projectId, row.id, {
              period: search.period,
              environment: environmentOf(search),
            }),
          )
        }
        onQueryChange={(updater) =>
          navigate({
            search: (prev) => ({
              ...prev,
              ...queriesTable.apply(updater, prev),
            }),
          })
        }
        period={<TablePeriod search={live} />}
      />
    </Page>
  );
}

/** The environments the query bars suggest: none while they load or fail. */
function useEnvironments(projectId: number): string[] {
  return useQuery(projectQueries.environments(projectId)).data ?? [];
}

/** A stale or shared `?page=` past the end, sent to the last page. */
function PageAt({
  search,
  page,
}: {
  search: PerformanceSearch;
  page: number | undefined;
}) {
  const { id: projectId } = Route.useParams();
  return (
    <Navigate
      to="/projects/$id/performance"
      params={{ id: projectId }}
      search={{ ...search, page }}
      replace
    />
  );
}

/** No transaction over the widest window, and nothing narrowing it. */
function isNothingYet(count: number, search: PerformanceSearch): boolean {
  const query = endpointsTable.read(search);
  return (
    count === 0 &&
    search.period === '90d' &&
    !search.kind &&
    query.search === '' &&
    query.filters.length === 0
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

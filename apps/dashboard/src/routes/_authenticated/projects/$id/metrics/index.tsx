import type { MetricsListResponse, ProjectResponse } from '@rustrak/client';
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
import { useDeferredValue, useMemo } from 'react';
import { metricQueries } from '@/features/metric/api/queries';
import { metricHref } from '@/features/metric/lib/href';
import {
  type MetricRef,
  metricId,
  metricsPage,
} from '@/features/metric/model/metric-view';
import {
  MetricsFigures,
  SamplesChart,
  TopMetrics,
} from '@/features/metric/ui/components/metrics-overview';
import { MetricsTable } from '@/features/metric/ui/components/metrics-table';
import { projectQueries } from '@/features/project/api/queries';
import { useTranslations } from '@/shared/i18n/use-translations';
import {
  lastPeriod,
  METRICS_PERIODS,
  type MetricsPeriod,
  metricsPeriod,
  periodHours,
} from '@/shared/lib/period';
import { searchString } from '@/shared/lib/search-params';
import {
  filterValue,
  type TableSearch,
  tableSearch,
} from '@/shared/lib/table-search';
import { PageLoading } from '@/shared/ui/components/page-loading';
import { PeriodFilter } from '@/shared/ui/components/period-filter';
import { QueryState } from '@/shared/ui/components/query-state';
import { useRouter } from '@/shared/ui/hooks/use-router';

const PAGE_SIZE = 50;

/** `type:` and `environment:` are the bar's keys; the rest is the name. */
const VARIANTS: FilterVariants = { type: 'options', environment: 'options' };

const table = tableSearch({
  variants: VARIANTS,
  pageSize: PAGE_SIZE,
  // The API reads one environment: a typed `environment:a,b` keeps its
  // first, so the bar never names one the table is not showing.
  normalise: (query) => ({
    ...query,
    sorting: query.sorting.slice(0, 1),
    filters: query.filters.map((filter) =>
      filter.id === 'environment' && Array.isArray(filter.value)
        ? { ...filter, value: filter.value.slice(0, 1) }
        : filter,
    ),
  }),
  defaultSort: { id: 'name', desc: false },
});

interface MetricsSearch extends TableSearch {
  period?: MetricsPeriod;
  /**
   * A metric named by an address from before the list (a saved link, a
   * monitor's): it opens that metric's page.
   */
  metric?: string;
  /** That address's query, which goes with it: see the metric's page. */
  agg?: string;
  group?: string;
  environment?: string;
}

function validateMetricsSearch(search: Record<string, unknown>): MetricsSearch {
  const metric = searchString(search.metric);
  return {
    ...table.validate(search),
    period: metricsPeriod(search.period),
    ...(metric && {
      metric,
      agg: searchString(search.agg),
      group: searchString(search.group),
      environment: searchString(search.environment),
    }),
  };
}

/** The window and environment the page reads: the table's and the overview's. */
function scopeOf(search: MetricsSearch) {
  return {
    period: search.period ?? lastPeriod.read(metricsPeriod),
    environment: filterValue(table.read(search), 'environment'),
  };
}

/** The metrics the window holds, whole: the table pages them itself. */
function listRead(projectId: number, search: MetricsSearch) {
  return metricQueries.list(projectId, scopeOf(search));
}

export const Route = createFileRoute('/_authenticated/projects/$id/metrics/')({
  validateSearch: validateMetricsSearch,
  loaderDeps: ({ search }) => scopeOf(search),
  loader: ({ context: { queryClient }, params, deps }) => {
    void queryClient.query(metricQueries.list(params.id, deps)).catch(noop);
    void queryClient.query(metricQueries.overview(params.id, deps)).catch(noop);
    void queryClient.query(projectQueries.environments(params.id)).catch(noop);
  },
  pendingComponent: MetricsLoading,
  component: MetricsPage,
});

/**
 * Metrics: the counters, gauges and distributions the SDKs send, listed as
 * the endpoints are. A row opens the metric's page, its chart and samples.
 * The page follows the address a beat behind: a new filter or window keeps
 * the rows on screen, dimmed, until the next are in.
 */
function MetricsPage() {
  const { id: projectId } = Route.useParams();
  const live = Route.useSearch();
  const search = useDeferredValue(live);
  const { data: project } = useSuspenseQuery(projectQueries.detail(projectId));
  const { data: metrics } = useSuspenseQuery(listRead(projectId, search));
  if (live.metric) {
    // An address from before the list: the metric's own page now.
    const { metric, agg, group, q, environment, period } = live;
    return (
      <Navigate
        to="/projects/$id/metrics/summary"
        params={{ id: projectId }}
        search={{ metric, agg, group, q, environment, period }}
        replace
      />
    );
  }
  return (
    <MetricsScreen
      project={project}
      metrics={metrics}
      loading={search !== live}
    />
  );
}

function MetricsLoading() {
  return (
    <PageLoading>
      <MetricsScreen loading={false} />
    </PageLoading>
  );
}

function MetricsScreen({
  project,
  metrics,
  loading,
}: {
  project?: ProjectResponse;
  metrics?: MetricsListResponse;
  loading: boolean;
}) {
  const t = useTranslations('metrics');
  const tPages = useTranslations('projectPages');
  const { id: projectId } = Route.useParams();
  const search = Route.useSearch();
  const navigate = Route.useNavigate();
  const router = useRouter();
  const query = table.read(search);
  const period = search.period ?? lastPeriod.read(metricsPeriod);
  const page = metrics ? metricsPage(metrics, query) : undefined;
  // Live, not the table's deferred search: the panels land on their own.
  const overview = useQuery({
    ...metricQueries.overview(projectId, scopeOf(search)),
    enabled: !!project,
    subscribed: !!project,
  });
  const trends = useMemo(
    () =>
      new Map(
        (overview.data?.trends ?? []).map((trend) => [
          metricId(trend),
          trend.counts,
        ]),
      ),
    [overview.data],
  );
  const open = (metric: MetricRef) =>
    metricHref(projectId, metric, {
      period: search.period,
      environment: filterValue(query, 'environment'),
    });

  // What the bar can suggest. The skeleton reads nothing: an observer that
  // unmounts mid-flight cancels the loader's request.
  const environments =
    useQuery({
      ...projectQueries.environments(projectId),
      enabled: !!project,
      subscribed: !!project,
    }).data ?? [];

  return (
    <div className="flex h-full flex-col">
      {project ? (
        <title>{tPages('metrics.meta.title', { project: project.name })}</title>
      ) : null}
      <PageHeader
        title={tPages('metrics.title')}
        summary={
          project && metrics
            ? [project.name, t('count', { count: metrics.length })]
            : [<Skeleton key="summary" className="h-4 w-48" />]
        }
        actions={
          <PeriodFilter
            choices={METRICS_PERIODS}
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
        }
      />
      {/* Empty under an environment filter is the table's own empty rows:
          the filter lives in its bar and must stay there to be cleared. */}
      {metrics?.length === 0 && !filterValue(query, 'environment') ? (
        <EmptyState
          title={tPages('metrics.emptyTitle')}
          description={tPages.rich('metrics.emptyDescription', {
            code: (chunks) => <code className="font-mono">{chunks}</code>,
          })}
        />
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
                <MetricsFigures
                  overview={data}
                  windowHours={periodHours(period)}
                />
              )}
            </QueryState>
            <div className="grid gap-4 lg:grid-cols-2">
              <Panel
                title={t('overview.samplesChart')}
                hint={t('overview.samplesHint')}
              >
                <QueryState
                  query={overview}
                  placeholder={<PanelPlaceholder height={220} />}
                  title={t('overview.samplesChart')}
                >
                  {(data) => <SamplesChart overview={data} />}
                </QueryState>
              </Panel>
              <Panel
                title={t('overview.topMetrics')}
                hint={t('overview.topMetricsHint')}
              >
                <QueryState
                  query={overview}
                  placeholder={<PanelPlaceholder height={180} />}
                  title={t('overview.topMetrics')}
                >
                  {(data) => <TopMetrics trends={data.trends} href={open} />}
                </QueryState>
              </Panel>
            </div>
          </div>
          <section className="flex min-h-96 flex-col gap-3">
            <h2 className="text-fg text-section">{t('overview.all')}</h2>
            <MetricsTable
              metrics={page?.items}
              total={page?.total ?? 0}
              query={query}
              loading={loading}
              environments={environments}
              trends={trends}
              onOpen={(metric) => router.push(open(metric))}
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

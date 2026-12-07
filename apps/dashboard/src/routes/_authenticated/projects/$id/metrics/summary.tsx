import type { MetricAggregate } from '@rustrak/client';
import {
  Button,
  NotificationIcon,
  Panel,
  PanelPlaceholder,
  RailBlock,
  SegmentedControl,
  SegmentedItem,
  Text,
} from '@rustrak/ui';
import { noop, useQuery } from '@tanstack/react-query';
import { createFileRoute, notFound } from '@tanstack/react-router';
import { useState } from 'react';
import { metricQueries } from '@/features/metric/api/queries';
import { newMonitorHref } from '@/features/metric/lib/href';
import {
  AGGREGATES,
  aggregatesFor,
  CHART_KINDS,
  type ChartKind,
  FIGURES,
  fromQuery,
  type MetricRef,
  matchesMetric,
  metricFromId,
  metricId,
  SAMPLE_SORTS,
  type SampleSort,
  toQuery,
  unitParam,
} from '@/features/metric/model/metric-view';
import { MetricChart } from '@/features/metric/ui/components/metric-chart';
import {
  GroupBreakdown,
  MetricAttributes,
  MetricFacts,
  MetricFigures,
  SamplePages,
  SampleTable,
} from '@/features/metric/ui/components/metric-detail';
import { MetricSearch } from '@/features/metric/ui/components/metric-search';
import { projectQueries } from '@/features/project/api/queries';
import { SavedViews } from '@/features/saved-view/ui/components/saved-views';
import { useTranslations } from '@/shared/i18n/use-translations';
import {
  lastPeriod,
  METRICS_PERIODS,
  type MetricsPeriod,
  metricsPeriod,
} from '@/shared/lib/period';
import {
  searchOneOf,
  searchPage,
  searchString,
} from '@/shared/lib/search-params';
import {
  DetailBody,
  DetailHeader,
  DetailMain,
  DetailRail,
} from '@/shared/ui/components/detail-layout';
import { Link } from '@/shared/ui/components/link';
import {
  EnvironmentSegment,
  PeriodFilter,
} from '@/shared/ui/components/period-filter';
import { QueryState } from '@/shared/ui/components/query-state';
import { ScopeBar } from '@/shared/ui/components/scope-bar';
import { usePageTrail } from '@/shared/ui/hooks/use-page-trail';
import { usePermissionsLater } from '@/shared/ui/hooks/use-permissions';

const PAGE_SIZE = 25;

const ALL_AGGREGATES = [
  ...new Set(Object.values(AGGREGATES).flat()),
] as MetricAggregate[];

interface MetricPageSearch {
  /** `type:name[:unit]`, see `metricId`. */
  metric?: string;
  /** One aggregate or several, comma separated (`p50,p99`). */
  agg?: string;
  group?: string;
  q?: string;
  environment?: string;
  period?: MetricsPeriod;
  /** Bars instead of areas; areas when absent. */
  chart?: ChartKind;
  /** The samples' order; newest first when absent. */
  sort?: SampleSort;
  page?: number;
}

/** `?agg=` with only the aggregates there are; none is no `agg`. */
function aggList(value: unknown): string | undefined {
  const known = (searchString(value) ?? '')
    .split(',')
    .filter((a) => (ALL_AGGREGATES as readonly string[]).includes(a));
  return known.length > 0 ? known.join(',') : undefined;
}

/** The address as typed search; a saved view's text goes through it too. */
function validateMetricSearch(
  search: Record<string, unknown>,
): MetricPageSearch {
  const metric = searchString(search.metric);
  return {
    metric: metric && metricFromId(metric) ? metric : undefined,
    agg: aggList(search.agg),
    group: searchString(search.group),
    q: searchString(search.q),
    environment: searchString(search.environment),
    period: metricsPeriod(search.period),
    chart: searchOneOf(search.chart, CHART_KINDS),
    sort: searchOneOf(search.sort, SAMPLE_SORTS),
    page: searchPage(search.page),
  };
}

/**
 * The page's reads for an address, built once for the loader and the page
 * so both name the same cache entries.
 */
function metricReads(
  projectId: number,
  search: MetricPageSearch,
  metric: MetricRef,
) {
  const scope = {
    period: search.period ?? lastPeriod.read(metricsPeriod),
    environment: search.environment,
  };
  const one = {
    ...scope,
    name: metric.name,
    type: metric.metric_type,
    unit: unitParam(metric),
  };
  const folded = {
    ...one,
    query: search.q,
    aggregate: aggregatesFor(metric.metric_type, search.agg).join(','),
    group_by: search.group,
  };
  return {
    list: metricQueries.list(projectId, scope),
    timeseries: metricQueries.timeseries(projectId, folded),
    figures: metricQueries.aggregates(projectId, {
      ...one,
      query: search.q,
      aggregate: FIGURES[metric.metric_type].join(','),
    }),
    breakdown: metricQueries.aggregates(projectId, folded),
    samples: metricQueries.samples(projectId, {
      ...one,
      query: search.q,
      sort: search.sort,
      page: search.page ?? 1,
      per_page: PAGE_SIZE,
    }),
    attributes: metricQueries.attributes(projectId, one),
  };
}

/**
 * One metric, laid out as an endpoint is: its name and window in the header,
 * its figures, chart and samples in the reading column, what describes it in
 * the rail. A row of the metrics list opens it, keeping the window and
 * environment it was read in.
 */
export const Route = createFileRoute(
  '/_authenticated/projects/$id/metrics/summary',
)({
  validateSearch: validateMetricSearch,
  // The metric *is* the address: without it there is nothing to show.
  beforeLoad: ({ search }) => {
    if (!search.metric) throw notFound();
  },
  // The chart's kind is drawn, not read.
  loaderDeps: ({ search: { chart: _, ...deps } }) => deps,
  // Every panel started here and landing on its own: nothing suspends, the
  // header is the address's and each panel draws its own placeholder.
  loader: ({ context: { queryClient }, params, deps }) => {
    const metric = deps.metric ? metricFromId(deps.metric) : undefined;
    if (metric) {
      const reads = metricReads(params.id, deps, metric);
      void queryClient.query(reads.list).catch(noop);
      void queryClient.query(reads.timeseries).catch(noop);
      void queryClient.query(reads.figures).catch(noop);
      void queryClient.query(reads.samples).catch(noop);
      void queryClient.query(reads.attributes).catch(noop);
      if (deps.group) void queryClient.query(reads.breakdown).catch(noop);
    }
    void queryClient.query(projectQueries.environments(params.id)).catch(noop);
  },
  component: MetricPage,
});

function MetricPage() {
  const search = Route.useSearch();
  const metric = search.metric ? metricFromId(search.metric) : undefined;
  // `beforeLoad` refused an address without one.
  return metric ? <MetricScreen metric={metric} /> : null;
}

function MetricScreen({ metric }: { metric: MetricRef }) {
  const t = useTranslations('metrics');
  const tPages = useTranslations('projectPages');
  const { id: projectId } = Route.useParams();
  const search = Route.useSearch();
  const navigate = Route.useNavigate();
  usePageTrail([{ label: metric.name, mono: true }]);
  const period = search.period ?? lastPeriod.read(metricsPeriod);
  const aggregates = aggregatesFor(metric.metric_type, search.agg);
  const kind = search.chart ?? 'area';
  const shown = metricId(metric);

  const reads = metricReads(projectId, search, metric);
  const list = useQuery(reads.list);
  const timeseries = useQuery(reads.timeseries);
  const figures = useQuery(reads.figures);
  const samples = useQuery(reads.samples);
  const attributes = useQuery(reads.attributes);
  const breakdown = useQuery({ ...reads.breakdown, enabled: !!search.group });
  const environments = useQuery(projectQueries.environments(projectId)).data;
  const [selectedId, setSelectedId] = useState<string>();

  // An address may name the metric in any unit; the list's are each one.
  const matching = list.data?.filter((m) => matchesMetric(metric, m)) ?? [];
  const summary = matching[0];
  // Values folded across several units carry none of them.
  const unit =
    matching.length === 1 ? (summary?.unit ?? null) : (metric.unit ?? null);
  // The groups the chart draws, in its order: its first aggregate's.
  const charted = (timeseries.data?.series ?? [])
    .filter((s) => s.aggregate === aggregates[0])
    .map((s) => s.group);

  /** A change to the query: the samples start over at their first page. */
  const narrow = (next: Partial<MetricPageSearch>) =>
    navigate({
      search: (prev) => ({ ...prev, metric: shown, ...next, page: undefined }),
    });

  return (
    <div className="flex h-full flex-col">
      <title>{tPages('metricDetail.meta.title', { name: metric.name })}</title>
      <DetailHeader>
        <div className="flex min-w-0 flex-col gap-1">
          <span className="text-fg-meta text-meta">
            {[t(`types.${metric.metric_type}`), unit]
              .filter(Boolean)
              .join(' · ')}
          </span>
          <h1 className="break-all font-mono text-fg text-page-title">
            {metric.name}
          </h1>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <CreateMonitorButton projectId={projectId} metric={metric} />
          <SavedViews
            projectId={projectId}
            page="metrics"
            search={search}
            onApply={(next) =>
              navigate({ search: validateMetricSearch(next), replace: true })
            }
          />
          <PeriodFilter
            choices={METRICS_PERIODS}
            period={period}
            onChange={(next) => narrow({ period: next })}
          />
        </div>
      </DetailHeader>

      <DetailBody>
        <DetailMain>
          {/* Narrow, the bar takes a row and the environment the next. */}
          <div className="flex flex-wrap items-center gap-2">
            <MetricSearch
              state={search}
              shown={metric}
              attributes={attributes.data ?? []}
              onChange={(next) =>
                narrow({
                  agg: undefined,
                  group: undefined,
                  q: undefined,
                  ...next,
                })
              }
            />
            <ScopeBar>
              <EnvironmentSegment
                environments={environments ?? []}
                environment={search.environment}
                onChange={(environment) => narrow({ environment })}
              />
            </ScopeBar>
          </div>

          <QueryState
            query={figures}
            placeholder={<PanelPlaceholder height={86} />}
            title={t('detail.figures')}
          >
            {(data) => (
              <MetricFigures
                type={metric.metric_type}
                samples={samples.data?.total_count ?? 0}
                values={data.rows[0]?.values ?? []}
                unit={unit}
              />
            )}
          </QueryState>

          <Panel
            title={t('chartOf', {
              aggregate: aggregates.map((a) => t(`aggregates.${a}`)).join(', '),
              name: metric.name,
            })}
            hint={
              search.group
                ? t('detail.splitBy', { group: search.group })
                : undefined
            }
            actions={
              <SegmentedControl
                aria-label={t('chartKind')}
                value={kind}
                onValueChange={(next) =>
                  navigate({
                    search: (prev) => ({
                      ...prev,
                      chart: next === 'area' ? undefined : (next as ChartKind),
                    }),
                    replace: true,
                  })
                }
              >
                {CHART_KINDS.map((k) => (
                  <SegmentedItem key={k} value={k}>
                    {t(`chartKinds.${k}`)}
                  </SegmentedItem>
                ))}
              </SegmentedControl>
            }
          >
            <QueryState
              query={timeseries}
              placeholder={<PanelPlaceholder height={220} />}
              title={t('chartFailed')}
            >
              {(data) => (
                <MetricChart
                  timeseries={data}
                  name={metric.name}
                  aggregates={aggregates}
                  unit={unit}
                  kind={kind}
                />
              )}
            </QueryState>
          </Panel>

          {search.group ? (
            <Panel
              flush
              title={t('detail.byGroup', { group: search.group })}
              hint={t('detail.byGroupHint')}
            >
              <QueryState
                query={breakdown}
                placeholder={<PanelPlaceholder height={160} />}
                title={t('aggregatesFailed')}
              >
                {(data) => (
                  <GroupBreakdown
                    rows={data.rows}
                    aggregates={aggregates}
                    group={search.group ?? ''}
                    charted={charted}
                    unit={unit}
                  />
                )}
              </QueryState>
            </Panel>
          ) : null}

          <Panel
            flush
            title={t('samples')}
            hint={t('detail.samplesHint')}
            footer={
              samples.data && samples.data.total_pages > 1 ? (
                <SamplePages
                  page={search.page ?? 1}
                  totalPages={samples.data.total_pages}
                  isPending={samples.isFetching}
                  onPageChange={(page) =>
                    navigate({
                      search: (prev) => ({
                        ...prev,
                        page: page === 1 ? undefined : page,
                      }),
                    })
                  }
                />
              ) : undefined
            }
          >
            <QueryState
              query={samples}
              placeholder={<PanelPlaceholder height={320} />}
              title={t('samples')}
            >
              {(page) => (
                <SampleTable
                  projectId={projectId}
                  rows={page.items}
                  sort={search.sort ?? '-timestamp'}
                  selectedId={selectedId}
                  onSelect={setSelectedId}
                  onSort={(sort) =>
                    narrow({ sort: sort === '-timestamp' ? undefined : sort })
                  }
                  onFilter={(key, value) =>
                    narrow({
                      q: toQuery([
                        ...fromQuery(search.q).filter((f) => f.key !== key),
                        { key, value },
                      ]),
                    })
                  }
                  onEnvironment={(environment) => narrow({ environment })}
                />
              )}
            </QueryState>
          </Panel>
        </DetailMain>

        <DetailRail>
          <RailBlock title={t('detail.details')}>
            <QueryState
              query={list}
              placeholder={<PanelPlaceholder height={140} />}
              title={t('detail.details')}
            >
              {() =>
                summary ? (
                  <MetricFacts
                    metric={summary}
                    environment={search.environment}
                  />
                ) : (
                  <Text variant="meta" tone="subtle">
                    {t('detail.noSamples')}
                  </Text>
                )
              }
            </QueryState>
          </RailBlock>
          <RailBlock title={t('columns.attributes')}>
            <QueryState
              query={attributes}
              placeholder={<PanelPlaceholder height={80} />}
              title={t('columns.attributes')}
            >
              {(keys) => (
                <MetricAttributes
                  keys={keys}
                  group={search.group}
                  onGroup={(group) => narrow({ group })}
                />
              )}
            </QueryState>
          </RailBlock>
        </DetailRail>
      </DetailBody>
    </div>
  );
}

/**
 * Sentry's "Save as monitor": the alerts' form for a new metric monitor,
 * filled in with the query on screen. Only for who may create monitors.
 */
function CreateMonitorButton({
  projectId,
  metric,
}: {
  projectId: number;
  metric: MetricRef;
}) {
  const t = useTranslations('metrics');
  const search = Route.useSearch();
  const permissions = usePermissionsLater();
  // Saving lands on the alerts' monitors, which only who reads alert rules
  // can open: without that the button would lead to a page that fails.
  if (
    !(
      permissions.can('monitors', 'create', projectId) &&
      permissions.can('alert-rules', 'read', projectId)
    )
  ) {
    return null;
  }
  return (
    <Button
      icon={NotificationIcon}
      render={
        <Link
          href={newMonitorHref(projectId, {
            metric: metricId(metric),
            agg: aggregatesFor(metric.metric_type, search.agg)[0],
            q: search.q,
            environment: search.environment,
          })}
        />
      }
    >
      {t('monitors.create')}
    </Button>
  );
}

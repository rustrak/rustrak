import { Panel, PanelPlaceholder, RailBlock } from '@rustrak/ui';
import { noop, useQuery } from '@tanstack/react-query';
import { createFileRoute, notFound } from '@tanstack/react-router';
import { transactionQueries } from '@/features/transaction/api/queries';
import { windowHours } from '@/features/transaction/model/endpoints';
import {
  CallsChart,
  EndpointFacts,
  EndpointFigures,
  LatencyChart,
  SlowestSamples,
  TimeBreakdown,
} from '@/features/transaction/ui/components/endpoint-detail';
import { useTranslations } from '@/shared/i18n/use-translations';
import {
  lastPeriod,
  PERFORMANCE_PERIODS,
  type PerformancePeriod,
  performancePeriod,
} from '@/shared/lib/period';
import { searchString } from '@/shared/lib/search-params';
import {
  DetailBody,
  DetailHeader,
  DetailMain,
  DetailRail,
} from '@/shared/ui/components/detail-layout';
import { PeriodFilter } from '@/shared/ui/components/period-filter';
import { QueryState } from '@/shared/ui/components/query-state';
import { usePageTrail } from '@/shared/ui/hooks/use-page-trail';

interface EndpointSearch {
  name?: string;
  op?: string;
  period?: PerformancePeriod;
  environment?: string;
}

/**
 * The page's four reads for a URL, built once for the loader and the
 * components so both name the same cache entries.
 */
function endpointReads(projectId: number, search: EndpointSearch) {
  const period = search.period ?? lastPeriod.read(performancePeriod);
  const group = {
    name: search.name ?? '',
    op: search.op,
    period,
    environment: search.environment,
  };
  return {
    stats: transactionQueries.group(projectId, group),
    trend: transactionQueries.groupTrend(projectId, group),
    breakdown: transactionQueries.groupBreakdown(projectId, group),
    samples: transactionQueries.list(projectId, {
      ...group,
      sort: 'slowest',
      per_page: 10,
    }),
  };
}

/**
 * One endpoint, laid out as the release page is: its name and window in the
 * header, how it is doing and how it moved in the reading column, the facts
 * that describe it in the rail. A row of the performance list opens it,
 * keeping the window and environment it was read in.
 */
export const Route = createFileRoute(
  '/_authenticated/projects/$id/performance/summary',
)({
  validateSearch: (search: Record<string, unknown>): EndpointSearch => ({
    name: searchString(search.name),
    op: searchString(search.op),
    period: performancePeriod(search.period),
    environment: searchString(search.environment),
  }),
  // The name *is* the address: without it there is no endpoint to show.
  beforeLoad: ({ search }) => {
    if (!search.name) throw notFound();
  },
  loaderDeps: ({ search }) => search,
  // Four reads, each started here and landing on its own. Nothing
  // suspends: the header is the address's, and each panel draws its own
  // placeholder, so the page needs no skeleton of its own.
  loader: ({ context: { queryClient }, params, deps }) => {
    const reads = endpointReads(params.id, deps);
    void queryClient.query(reads.stats).catch(noop);
    void queryClient.query(reads.trend).catch(noop);
    void queryClient.query(reads.breakdown).catch(noop);
    void queryClient.query(reads.samples).catch(noop);
  },
  component: EndpointPage,
});

function EndpointPage() {
  const t = useTranslations('performance.detail');
  const tPages = useTranslations('projectPages');
  const { id: projectId } = Route.useParams();
  const search = Route.useSearch();
  const navigate = Route.useNavigate();
  const period = search.period ?? lastPeriod.read(performancePeriod);
  const name = search.name ?? '';
  const op = search.op ?? null;
  usePageTrail([{ label: name, mono: true }]);

  const reads = endpointReads(projectId, search);
  const stats = useQuery(reads.stats);
  const trend = useQuery(reads.trend);
  const breakdown = useQuery(reads.breakdown);
  const samples = useQuery(reads.samples);

  return (
    <div className="flex h-full flex-col">
      <title>
        {tPages('summary.meta.title', {
          name: search.name ?? tPages('summary.meta.fallbackName'),
        })}
      </title>
      <DetailHeader>
        <div className="flex min-w-0 flex-col gap-1">
          {op ? <span className="text-fg-meta text-meta">{op}</span> : null}
          <h1 className="break-all font-mono text-fg text-page-title">
            {name}
          </h1>
        </div>
        <PeriodFilter
          choices={PERFORMANCE_PERIODS}
          period={period}
          onChange={(next) =>
            navigate({
              search: (prev) => ({
                ...prev,
                period: next,
              }),
              replace: true,
            })
          }
        />
      </DetailHeader>

      <DetailBody>
        <DetailMain>
          <QueryState
            query={stats}
            placeholder={<PanelPlaceholder height={104} />}
            title={t('figures')}
          >
            {(group) =>
              group ? (
                <EndpointFigures
                  group={group}
                  windowHours={windowHours(period)}
                />
              ) : (
                <p className="text-fg-subtle text-meta">{t('noSamples')}</p>
              )
            }
          </QueryState>
          <Panel title={t('breakdown.title')} hint={t('breakdown.hint')}>
            <QueryState
              query={breakdown}
              placeholder={<PanelPlaceholder height={160} />}
              title={t('breakdown.title')}
            >
              {(data) => <TimeBreakdown breakdown={data} />}
            </QueryState>
          </Panel>
          <Panel title={t('latency')} hint={t('latencyHint')}>
            <QueryState
              query={trend}
              placeholder={<PanelPlaceholder height={220} />}
              title={t('latency')}
            >
              {(points) => <LatencyChart points={points} />}
            </QueryState>
          </Panel>
          <Panel title={t('calls')} hint={t('callsHint')}>
            <QueryState
              query={trend}
              placeholder={<PanelPlaceholder height={220} />}
              title={t('calls')}
            >
              {(points) => <CallsChart points={points} />}
            </QueryState>
          </Panel>
          <Panel flush title={t('slowest')} hint={t('slowestHint')}>
            <QueryState
              query={samples}
              placeholder={<PanelPlaceholder height={240} />}
              title={t('slowest')}
            >
              {(page) => (
                <SlowestSamples projectId={projectId} rows={page.items} />
              )}
            </QueryState>
          </Panel>
        </DetailMain>
        <DetailRail>
          <RailBlock title={t('details')}>
            <QueryState
              query={stats}
              placeholder={<PanelPlaceholder height={160} />}
              title={t('details')}
            >
              {(group) =>
                group ? (
                  <EndpointFacts
                    group={group}
                    op={op}
                    environment={search.environment}
                  />
                ) : null
              }
            </QueryState>
          </RailBlock>
        </DetailRail>
      </DetailBody>
    </div>
  );
}

import { EmptyState, Panel, PanelPlaceholder, RailBlock } from '@rustrak/ui';
import { noop, useQuery } from '@tanstack/react-query';
import { createFileRoute } from '@tanstack/react-router';
import { useTranslations } from 'use-intl';
import { transactionQueries } from '@/features/transaction/api/queries';
import {
  QueryCallsChart,
  QueryDurationChart,
  QueryEndpoints,
  QueryFigures,
  QuerySamples,
  QueryStatement,
} from '@/features/transaction/ui/components/slow-query-detail';
import {
  DEFAULT_PERIOD,
  PERFORMANCE_PERIODS,
  type PerformancePeriod,
  performancePeriod,
  periodParam,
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

interface QuerySearch {
  period?: PerformancePeriod;
  environment?: string;
}

/** The page's one read for a URL, for the loader and the component alike. */
function queryRead(projectId: number, queryId: string, search: QuerySearch) {
  return transactionQueries.slowQuery(projectId, queryId, {
    period: search.period ?? DEFAULT_PERIOD,
    environment: search.environment,
  });
}

/**
 * One database statement shape, laid out as an endpoint's page: its figures
 * and trend, the endpoints and jobs it runs in and its slowest calls, the
 * statement itself in the rail. A row of the queries tab opens it, keeping
 * the window and environment it was read in.
 */
export const Route = createFileRoute(
  '/_authenticated/projects/$id/performance/queries/$queryId',
)({
  validateSearch: (search: Record<string, unknown>): QuerySearch => ({
    period: performancePeriod(search.period),
    environment: searchString(search.environment),
  }),
  loaderDeps: ({ search }) => search,
  // One read, landing in every panel. Nothing suspends: each panel draws
  // its own placeholder, so the page needs no skeleton of its own.
  loader: ({ context: { queryClient }, params, deps }) => {
    void queryClient
      .query(queryRead(params.id, params.queryId, deps))
      .catch(noop);
  },
  component: QueryPage,
});

function QueryPage() {
  const t = useTranslations('performance.queries.detail');
  const tDetail = useTranslations('performance.detail');
  const tPages = useTranslations('projectPages');
  const { id: projectId, queryId } = Route.useParams();
  const search = Route.useSearch();
  const navigate = Route.useNavigate();
  const period = search.period ?? DEFAULT_PERIOD;
  const detail = useQuery(queryRead(projectId, queryId, search));
  const shape = detail.data?.summary.query;
  usePageTrail([{ label: t('crumb') }]);

  return (
    <div className="flex h-full flex-col">
      <title>{tPages('query.meta.title')}</title>
      <DetailHeader>
        <div className="flex min-w-0 flex-col gap-1">
          <span className="text-fg-meta text-meta">
            {detail.data?.summary.op ?? t('crumb')}
          </span>
          <h1 className="line-clamp-3 break-all font-mono text-fg text-page-title">
            {shape ?? queryId}
          </h1>
        </div>
        <PeriodFilter
          choices={PERFORMANCE_PERIODS}
          period={period}
          onChange={(next) =>
            navigate({
              search: (prev) => ({ ...prev, period: periodParam(next) }),
              replace: true,
            })
          }
        />
      </DetailHeader>

      {detail.data === null ? (
        <EmptyState
          title={t('noCalls')}
          description={t('noCallsDescription')}
        />
      ) : (
        <DetailBody>
          <DetailMain>
            <QueryState
              query={detail}
              placeholder={<PanelPlaceholder height={104} />}
              title={tDetail('figures')}
            >
              {(data) => data && <QueryFigures detail={data} />}
            </QueryState>
            <Panel title={tDetail('duration')} hint={t('durationHint')}>
              <QueryState
                query={detail}
                placeholder={<PanelPlaceholder height={220} />}
                title={tDetail('duration')}
              >
                {(data) => data && <QueryDurationChart points={data.points} />}
              </QueryState>
            </Panel>
            <Panel title={tDetail('calls')} hint={t('throughputHint')}>
              <QueryState
                query={detail}
                placeholder={<PanelPlaceholder height={220} />}
                title={tDetail('calls')}
              >
                {(data) => data && <QueryCallsChart points={data.points} />}
              </QueryState>
            </Panel>
            <Panel flush title={t('endpoints')} hint={t('endpointsHint')}>
              <QueryState
                query={detail}
                placeholder={<PanelPlaceholder height={200} />}
                title={t('endpoints')}
              >
                {(data) =>
                  data && (
                    <QueryEndpoints
                      projectId={projectId}
                      rows={data.endpoints}
                      scope={{
                        period: search.period,
                        environment: search.environment,
                      }}
                    />
                  )
                }
              </QueryState>
            </Panel>
            <Panel flush title={t('slowest')} hint={tDetail('slowestHint')}>
              <QueryState
                query={detail}
                placeholder={<PanelPlaceholder height={240} />}
                title={t('slowest')}
              >
                {(data) =>
                  data && (
                    <QuerySamples projectId={projectId} rows={data.samples} />
                  )
                }
              </QueryState>
            </Panel>
          </DetailMain>
          <DetailRail>
            <RailBlock title={t('statement')}>
              <QueryState
                query={detail}
                placeholder={<PanelPlaceholder height={160} />}
                title={t('statement')}
              >
                {(data) => data && <QueryStatement detail={data} />}
              </QueryState>
            </RailBlock>
          </DetailRail>
        </DetailBody>
      )}
    </div>
  );
}

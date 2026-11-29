import type { PerformanceOverview } from '@rustrak/client';
import {
  Button,
  Panel,
  PanelPlaceholder,
  SegmentedControl,
  SegmentedItem,
} from '@rustrak/ui';
import { useQuery } from '@tanstack/react-query';
import type { ReactNode } from 'react';
import { useTranslations } from 'use-intl';
import { projectQueries } from '@/features/project/api/queries';
import {
  TRANSACTION_KINDS,
  type TransactionKind,
} from '@/features/transaction/model/performance';
import {
  CallsChart,
  LatencyChart,
} from '@/features/transaction/ui/components/endpoint-detail';
import {
  OverviewFigures,
  TimeBreakdownChart,
  TopEndpoints,
  TopQueries,
} from '@/features/transaction/ui/components/performance-overview';
import { DEFAULT_PERIOD, PERFORMANCE_PERIODS } from '@/shared/lib/period';
import {
  EnvironmentSegment,
  PeriodSegment,
} from '@/shared/ui/components/period-filter';
import { QueryState } from '@/shared/ui/components/query-state';
import { ScopeBar } from '@/shared/ui/components/scope-bar';
import {
  environmentOf,
  type PerformanceSearch,
  performanceReads,
  type ScopeChange,
} from './reads';

/**
 * Requests, jobs or both: a toggle in sight, since a job's minutes and a
 * page's milliseconds make one p95 that describes neither.
 */
function KindToggle({
  kind,
  onChange,
}: {
  kind?: TransactionKind;
  onChange: (kind: TransactionKind | undefined) => void;
}) {
  const t = useTranslations('performance.overview.kinds');
  return (
    <SegmentedControl
      aria-label={t('label')}
      value={kind ?? 'all'}
      onValueChange={(value) =>
        onChange(value === 'all' ? undefined : (value as TransactionKind))
      }
    >
      <SegmentedItem value="all">{t('all')}</SegmentedItem>
      {TRANSACTION_KINDS.map((value) => (
        <SegmentedItem key={value} value={value}>
          {t(value)}
        </SegmentedItem>
      ))}
    </SegmentedControl>
  );
}

/**
 * The overview's scope: requests or jobs, the environment and the window,
 * which every panel below reads.
 */
export function OverviewScopeBar({
  projectId,
  search,
  environment,
  held = false,
  onChange,
}: {
  projectId: number;
  search: PerformanceSearch;
  environment?: string;
  /** In the skeleton: its choices are not asked for. */
  held?: boolean;
  onChange: (change: ScopeChange) => void;
}) {
  const environments =
    useQuery({
      ...projectQueries.environments(projectId),
      enabled: !held,
      subscribed: !held,
    }).data ?? [];
  return (
    <div className="flex flex-wrap items-center gap-2">
      <KindToggle kind={search.kind} onChange={(kind) => onChange({ kind })} />
      <ScopeBar>
        <EnvironmentSegment
          environments={environments}
          environment={environment}
          onChange={(value) => onChange({ environment: value })}
        />
        <PeriodSegment
          choices={PERFORMANCE_PERIODS}
          period={search.period ?? DEFAULT_PERIOD}
          onChange={(value) => onChange({ period: value })}
        />
      </ScopeBar>
    </div>
  );
}

/**
 * The overview's panels below its figures, each landing with its own read:
 * the span reads behind the breakdown and the queries are the slow ones, and
 * hold up nothing.
 */
export function OverviewTab({
  projectId,
  search,
  overview,
  scopeBar,
  onAllQueries,
  loading = false,
}: {
  projectId: number;
  search: PerformanceSearch;
  /** Absent while it loads: the figures and the trend are placeholders. */
  overview?: PerformanceOverview;
  scopeBar: ReactNode;
  /** Opens the queries tab, keeping the scope. */
  onAllQueries: () => void;
  /** Another scope is on its way: the panels stay, dimmed. */
  loading?: boolean;
}) {
  const t = useTranslations('performance.overview');
  const tDetail = useTranslations('performance.detail');
  const reads = performanceReads(projectId, search);
  const idle = { enabled: !!overview, subscribed: !!overview };
  const breakdown = useQuery({ ...reads.breakdown, ...idle });
  const topWeb = useQuery({ ...reads.topWeb, ...idle });
  const topJobs = useQuery({ ...reads.topJobs, ...idle });
  const topQueries = useQuery({ ...reads.topQueries, ...idle });
  // The page's own period: the pages a row opens read a missing one as the
  // default.
  const scope = { period: search.period, environment: environmentOf(search) };

  return (
    <div
      className={`grid gap-4 transition-opacity ${loading ? 'opacity-60' : ''}`}
    >
      {scopeBar}
      {overview ? (
        <OverviewFigures overview={overview} />
      ) : (
        <PanelPlaceholder height={92} />
      )}
      <div className="grid gap-4 xl:grid-cols-2">
        <Panel title={t('responseTime')} hint={tDetail('latencyHint')}>
          {overview ? (
            <LatencyChart points={overview.points} />
          ) : (
            <PanelPlaceholder height={220} />
          )}
        </Panel>
        <Panel title={t('throughput')} hint={tDetail('callsHint')}>
          {overview ? (
            <CallsChart points={overview.points} />
          ) : (
            <PanelPlaceholder height={220} />
          )}
        </Panel>
      </div>
      <Panel
        title={t('breakdown')}
        hint={
          breakdown.data && breakdown.data.sampled < breakdown.data.count
            ? t('breakdownSampled', {
                sampled: breakdown.data.sampled,
                count: breakdown.data.count,
              })
            : t('breakdownHint')
        }
      >
        <QueryState
          query={breakdown}
          placeholder={<PanelPlaceholder height={272} />}
          title={t('breakdown')}
        >
          {(data) => <TimeBreakdownChart breakdown={data} />}
        </QueryState>
      </Panel>
      <div className="grid gap-4 xl:grid-cols-2">
        <Panel flush title={t('topWeb')} hint={t('topHint')}>
          <QueryState
            query={topWeb}
            placeholder={<PanelPlaceholder height={200} />}
            title={t('topWeb')}
          >
            {(page) => (
              <TopEndpoints
                projectId={projectId}
                rows={page.items}
                scope={scope}
                empty={t('noWeb')}
              />
            )}
          </QueryState>
        </Panel>
        <Panel flush title={t('topJobs')} hint={t('topHint')}>
          <QueryState
            query={topJobs}
            placeholder={<PanelPlaceholder height={200} />}
            title={t('topJobs')}
          >
            {(page) => (
              <TopEndpoints
                projectId={projectId}
                rows={page.items}
                scope={scope}
                empty={t('noJobs')}
              />
            )}
          </QueryState>
        </Panel>
      </div>
      <Panel
        flush
        title={t('topQueries')}
        hint={t('topQueriesHint')}
        actions={
          <Button variant="ghost" size="sm" onClick={onAllQueries}>
            {t('allQueries')}
          </Button>
        }
      >
        <QueryState
          query={topQueries}
          placeholder={<PanelPlaceholder height={200} />}
          title={t('topQueries')}
        >
          {(page) => (
            <TopQueries projectId={projectId} rows={page.items} scope={scope} />
          )}
        </QueryState>
      </Panel>
    </div>
  );
}

import type {
  SlowQueryDetail,
  SlowQueryEndpoint,
  SlowQueryPoint,
  SlowQuerySample,
} from '@rustrak/client';
import {
  BarsChart,
  FactList,
  Figure,
  FigureStrip,
  formatSpanDuration,
  TimeSeriesChart,
} from '@rustrak/ui';
import type { ReactNode } from 'react';
import { useFormatter, useTranslations } from 'use-intl';
import { endpointHref } from '@/features/transaction/model/endpoints';
import { useRelativeTime } from '@/shared/i18n/use-now';
import { axisDuration, isDaily } from '@/shared/lib/chart-format';
import { Link } from '@/shared/ui/components/link';
import { useBucketLabel } from '@/shared/ui/hooks/use-bucket-label';

/*
 * The pieces of one statement's page, laid out as an endpoint's: its figures
 * and how it moved in the reading column, where it runs and its slowest
 * calls below, the statement itself in the rail.
 */

/** How often it runs, how long it takes, and its share of database time. */
export function QueryFigures({ detail }: { detail: SlowQueryDetail }) {
  const t = useTranslations('performance.queries.detail');
  const tDetail = useTranslations('performance.detail');
  const format = useFormatter();
  const { summary } = detail;
  const figures: [string, ReactNode, ReactNode][] = [
    [
      tDetail('callsFigure'),
      format.number(summary.calls, 'compact'),
      tDetail('perMinute', {
        rate: format.number(summary.per_minute, { maximumFractionDigits: 2 }),
      }),
    ],
    [
      t('mean'),
      formatSpanDuration(summary.mean_ms),
      tDetail('p50', { time: formatSpanDuration(detail.p50_ms) }),
    ],
    [
      'p95',
      formatSpanDuration(detail.p95_ms),
      t('max', { time: formatSpanDuration(summary.max_ms) }),
    ],
    [
      t('impact'),
      format.number(summary.impact, {
        style: 'percent',
        maximumFractionDigits: 1,
      }),
      tDetail('totalTime', { time: formatSpanDuration(summary.total_ms) }),
    ],
  ];
  return (
    <FigureStrip className="grid-cols-2 xl:grid-cols-4">
      {figures.map(([label, value, footnote]) => (
        <Figure key={label} label={label} value={value} footnote={footnote} />
      ))}
    </FigureStrip>
  );
}

/** Its mean and p95 per bucket; an empty bucket is a gap, not a zero. */
export function QueryDurationChart({ points }: { points: SlowQueryPoint[] }) {
  const t = useTranslations('performance.queries.detail');
  const tDetail = useTranslations('performance.detail');
  const label = useBucketLabel(isDaily(points));
  return (
    <TimeSeriesChart
      data={points.map((p) => ({
        t: new Date(p.bucket).getTime(),
        mean: p.calls ? p.mean_ms : null,
        p95: p.calls ? p.p95_ms : null,
      }))}
      series={[
        { key: 'mean', label: t('mean'), color: 'var(--chart-1)' },
        { key: 'p95', label: 'p95', color: 'var(--chart-2)' },
      ]}
      xKey="t"
      height={220}
      formatX={label}
      formatY={axisDuration}
      label={tDetail('duration')}
    />
  );
}

/** Its calls per bucket. */
export function QueryCallsChart({ points }: { points: SlowQueryPoint[] }) {
  const tDetail = useTranslations('performance.detail');
  const format = useFormatter();
  const label = useBucketLabel(isDaily(points));
  return (
    <BarsChart
      data={points.map((p) => ({
        t: new Date(p.bucket).getTime(),
        calls: p.calls,
      }))}
      series={[
        { key: 'calls', label: tDetail('calls'), color: 'var(--chart-3)' },
      ]}
      xKey="t"
      integer
      height={220}
      formatX={label}
      formatY={(v) => format.number(v, 'compact')}
      label={tDetail('calls')}
    />
  );
}

/**
 * The endpoints and jobs it runs in, the most of its time first. Calls per
 * transaction above one is the same statement run in a loop: an N+1.
 */
export function QueryEndpoints({
  projectId,
  rows,
  scope,
}: {
  projectId: number;
  rows: SlowQueryEndpoint[];
  scope: { period?: string; environment?: string };
}) {
  const t = useTranslations('performance.queries.detail');
  const tColumns = useTranslations('performance.columns');
  const format = useFormatter();
  if (rows.length === 0) {
    return <p className="px-5 text-fg-subtle text-meta">{t('noEndpoints')}</p>;
  }
  return (
    <table className="w-full table-fixed text-meta">
      <thead>
        <tr className="text-left text-column text-fg-meta">
          <th className="px-5 pb-2 font-normal">{t('endpoint')}</th>
          <th className="w-20 pb-2 text-right font-normal">{t('share')}</th>
          <th className="w-20 pb-2 text-right font-normal">
            {tColumns('calls')}
          </th>
          <th className="w-28 px-5 pb-2 text-right font-normal max-sm:hidden">
            {t('perTransaction')}
          </th>
        </tr>
      </thead>
      <tbody className="divide-y divide-border-divider border-border-divider border-t">
        {rows.map((row) => (
          <tr
            key={`${row.op ?? ''} ${row.transaction_name}`}
            className="relative hover:bg-surface-hover"
          >
            <td className="px-5 py-2.5">
              <Link
                href={endpointHref(
                  projectId,
                  { name: row.transaction_name, op: row.op },
                  scope,
                )}
                className="flex min-w-0 items-baseline gap-2 after:absolute after:inset-0"
              >
                <span
                  className="truncate font-mono text-fg text-mono-sm"
                  title={row.transaction_name}
                >
                  {row.transaction_name}
                </span>
                {row.op ? (
                  <span className="shrink-0 text-fg-subtle">{row.op}</span>
                ) : null}
              </Link>
            </td>
            <td className="py-2.5 text-right text-fg-secondary tabular-nums">
              {format.number(row.share, {
                style: 'percent',
                maximumFractionDigits: 0,
              })}
            </td>
            <td className="py-2.5 text-right text-fg-secondary tabular-nums">
              {format.number(row.calls, 'compact')}
            </td>
            <td className="px-5 py-2.5 text-right text-fg-secondary tabular-nums max-sm:hidden">
              {format.number(row.calls / Math.max(row.transactions, 1), {
                maximumFractionDigits: 1,
              })}
            </td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

/** Its slowest calls, each opening the trace it ran in. */
export function QuerySamples({
  projectId,
  rows,
}: {
  projectId: number;
  rows: SlowQuerySample[];
}) {
  const t = useTranslations('performance.queries.detail');
  const tDetail = useTranslations('performance.detail');
  const relativeTime = useRelativeTime();
  const longest = Math.max(...rows.map((r) => r.duration_ms), 1);
  return (
    <table className="w-full table-fixed text-meta">
      <thead>
        <tr className="text-left text-column text-fg-meta">
          <th className="w-2/5 px-5 pb-2 font-normal">{tDetail('duration')}</th>
          <th className="pb-2 font-normal">{t('transaction')}</th>
          <th className="w-28 px-5 pb-2 text-right font-normal">
            {tDetail('when')}
          </th>
        </tr>
      </thead>
      <tbody className="divide-y divide-border-divider border-border-divider border-t">
        {rows.map((row) => {
          const bar = (
            <>
              <span className="w-16 shrink-0 text-right font-mono text-fg text-mono-sm tabular-nums">
                {formatSpanDuration(row.duration_ms)}
              </span>
              <span className="h-1.5 min-w-0 flex-1 overflow-hidden rounded-pill bg-surface-chip">
                <span
                  className="block h-full rounded-pill bg-chart-2"
                  style={{ width: `${(row.duration_ms / longest) * 100}%` }}
                />
              </span>
            </>
          );
          return (
            <tr key={row.span_id} className="relative hover:bg-surface-hover">
              <td className="px-5 py-2.5">
                {row.transaction_id ? (
                  <Link
                    href={`/projects/${projectId}/performance/${row.transaction_id}`}
                    className="flex items-center gap-3 after:absolute after:inset-0"
                  >
                    {bar}
                  </Link>
                ) : (
                  <span className="flex items-center gap-3">{bar}</span>
                )}
              </td>
              <td
                className="truncate py-2.5 font-mono text-fg-secondary text-mono-sm"
                title={row.transaction_name ?? undefined}
              >
                {row.transaction_name ?? t('streamed')}
              </td>
              <td className="px-5 py-2.5 text-right text-fg-subtle">
                {relativeTime(new Date(row.start_timestamp))}
              </td>
            </tr>
          );
        })}
      </tbody>
    </table>
  );
}

/** The statement's shape and how it ran once, in the rail. */
export function QueryStatement({ detail }: { detail: SlowQueryDetail }) {
  const t = useTranslations('performance.queries.detail');
  const tDetail = useTranslations('performance.detail');
  return (
    <div className="flex flex-col gap-4">
      <FactList
        facts={[[tDetail('operation'), detail.summary.op]]}
        className="gap-y-2.5"
        valueClassName="truncate text-right font-mono text-fg-secondary"
      />
      <div className="flex flex-col gap-1.5">
        <span className="text-fg-meta text-meta">{t('slowestStatement')}</span>
        <pre className="max-h-96 overflow-auto whitespace-pre-wrap break-words rounded-lg border border-border bg-surface px-3 py-2 font-mono text-fg-secondary text-mono-sm">
          {detail.sample}
        </pre>
      </div>
    </div>
  );
}

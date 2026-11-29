import type {
  PerformanceOverview,
  SlowQuery,
  TimeBreakdown,
  TransactionStatsResponse,
} from '@rustrak/client';
import {
  BarsChart,
  Figure,
  FigureStrip,
  formatSpanDuration,
} from '@rustrak/ui';
import type { ReactNode } from 'react';
import { useFormatter, useTranslations } from 'use-intl';
import {
  endpointHref,
  FAILURE_TEXT,
  failureTone,
} from '@/features/transaction/model/endpoints';
import {
  breakdownSeries,
  categoryShares,
  headline,
  queryHref,
  TIME_CATEGORIES,
  type TimeCategory,
} from '@/features/transaction/model/performance';
import { ShareBar } from '@/features/transaction/ui/components/share-bar';
import { axisDuration, isDaily } from '@/shared/lib/chart-format';
import { Link } from '@/shared/ui/components/link';
import { MetricDeltaText } from '@/shared/ui/components/metric-delta';
import { useBucketLabel } from '@/shared/ui/hooks/use-bucket-label';

/*
 * The overview tab of the performance page: how the whole project did over
 * the window, where its time went, and the endpoints, jobs and statements
 * that took the most of it.
 */

/** Each category's colour, the same in the chart and its legend. */
const CATEGORY_COLOR: Record<TimeCategory, string> = {
  database_ms: 'var(--chart-1)',
  http_ms: 'var(--chart-2)',
  cache_ms: 'var(--chart-3)',
  view_ms: 'var(--chart-4)',
  other_ms: 'var(--chart-5)',
};

/** The scope a link out of the overview keeps. */
interface OverviewScope {
  period?: string;
  environment?: string;
}

/**
 * Four figures in one strip: how much ran, how slow the middle and the tail
 * were, how much failed, each against the window of the same length before.
 */
export function OverviewFigures({
  overview,
}: {
  overview: PerformanceOverview;
}) {
  const t = useTranslations('performance.overview');
  const format = useFormatter();
  const pairs = headline(overview);
  const percent = (value: number) =>
    format.number(value, { style: 'percent', maximumFractionDigits: 1 });
  const tone = failureTone(pairs.failureRate.current);
  const previous = (value: number | null, text: (v: number) => string) =>
    value === null ? null : t('previous', { value: text(value) });
  const perMinute = (value: number) =>
    format.number(value, { maximumFractionDigits: value < 10 ? 2 : 0 });

  const figures: [string, ReactNode, ReactNode, ReactNode][] = [
    [
      t('throughput'),
      t('perMinute', { rate: perMinute(pairs.throughput.current) }),
      <MetricDeltaText
        key="delta"
        metric={pairs.throughput}
        rising="neutral"
      />,
      previous(pairs.throughput.previous, perMinute),
    ],
    [
      'p50',
      formatSpanDuration(pairs.p50.current),
      <MetricDeltaText key="delta" metric={pairs.p50} />,
      previous(pairs.p50.previous, formatSpanDuration),
    ],
    [
      'p95',
      formatSpanDuration(pairs.p95.current),
      <MetricDeltaText key="delta" metric={pairs.p95} />,
      previous(pairs.p95.previous, formatSpanDuration),
    ],
    [
      t('failureRate'),
      <span key="rate" className={tone ? FAILURE_TEXT[tone] : undefined}>
        {percent(pairs.failureRate.current)}
      </span>,
      <MetricDeltaText key="delta" metric={pairs.failureRate} />,
      previous(pairs.failureRate.previous, percent),
    ],
  ];

  return (
    <FigureStrip className="grid-cols-2 xl:grid-cols-4">
      {figures.map(([label, value, delta, footnote]) => (
        <Figure
          key={label}
          label={
            <span className="flex items-center justify-between gap-2">
              {label}
              {delta}
            </span>
          }
          value={value}
          footnote={footnote}
        />
      ))}
    </FigureStrip>
  );
}

/**
 * The average transaction of each bucket, stacked by what its time went
 * to: the stack is the mean response time, its layers where it was spent.
 */
export function TimeBreakdownChart({
  breakdown,
}: {
  breakdown: TimeBreakdown;
}) {
  const t = useTranslations('performance.overview');
  const format = useFormatter();
  const label = useBucketLabel(isDaily(breakdown.points));
  const shares = categoryShares(breakdown.time);
  return (
    <div className="flex flex-col gap-3">
      <BarsChart
        data={breakdownSeries(breakdown.points)}
        series={TIME_CATEGORIES.map((key) => ({
          key,
          label: t(`categories.${key}`),
          color: CATEGORY_COLOR[key],
        }))}
        stacked
        xKey="t"
        height={240}
        formatX={label}
        formatY={axisDuration}
        label={t('breakdown')}
      />
      {/* The chart's legend names the layers; this says how the window split. */}
      <p className="text-fg-subtle text-meta">
        {t('windowSplit')}{' '}
        {format.list(
          TIME_CATEGORIES.map((key) => (
            <span key={key}>
              {t(`categories.${key}`)}{' '}
              <span className="text-fg-secondary tabular-nums">
                {format.number(shares[key], {
                  style: 'percent',
                  maximumFractionDigits: 0,
                })}
              </span>
            </span>
          )),
          { type: 'conjunction' },
        )}
      </p>
    </div>
  );
}

/**
 * The endpoints or jobs that took the most of the window's time, each row
 * opening the endpoint's page.
 */
export function TopEndpoints({
  projectId,
  rows,
  scope,
  empty,
}: {
  projectId: number;
  rows: TransactionStatsResponse[];
  scope: OverviewScope;
  empty: string;
}) {
  const t = useTranslations('performance.overview');
  const tColumns = useTranslations('performance.columns');
  const format = useFormatter();
  if (rows.length === 0) {
    return <p className="px-5 text-fg-subtle text-meta">{empty}</p>;
  }
  return (
    <table className="w-full table-fixed text-meta">
      <thead>
        <tr className="text-left text-column text-fg-meta">
          <th className="px-5 pb-2 font-normal">{t('endpoint')}</th>
          <th className="w-36 pb-2 font-normal max-sm:hidden">
            {tColumns('timeSpent')}
          </th>
          <th className="w-20 pb-2 text-right font-normal">
            {tColumns('calls')}
          </th>
          <th className="w-24 px-5 pb-2 text-right font-normal">p95</th>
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
                className="block truncate font-mono text-fg text-mono-sm after:absolute after:inset-0"
                title={row.transaction_name}
              >
                {row.transaction_name}
              </Link>
            </td>
            <td className="py-2.5 pr-4 max-sm:hidden">
              <ShareBar share={row.time_share} />
            </td>
            <td className="py-2.5 text-right text-fg-secondary tabular-nums">
              {format.number(row.count, 'compact')}
            </td>
            <td className="px-5 py-2.5 text-right text-fg-secondary tabular-nums">
              {formatSpanDuration(row.p95_ms)}
            </td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

/**
 * The statements that took the most of the window's database time, each
 * row opening the statement's page.
 */
export function TopQueries({
  projectId,
  rows,
  scope,
}: {
  projectId: number;
  rows: SlowQuery[];
  scope: OverviewScope;
}) {
  const t = useTranslations('performance.overview');
  const tColumns = useTranslations('performance.columns');
  const format = useFormatter();
  if (rows.length === 0) {
    return <p className="px-5 text-fg-subtle text-meta">{t('noQueries')}</p>;
  }
  return (
    <table className="w-full table-fixed text-meta">
      <thead>
        <tr className="text-left text-column text-fg-meta">
          <th className="px-5 pb-2 font-normal">{t('query')}</th>
          <th className="w-36 pb-2 font-normal max-sm:hidden">{t('impact')}</th>
          <th className="w-20 pb-2 text-right font-normal">
            {tColumns('calls')}
          </th>
          <th className="w-24 px-5 pb-2 text-right font-normal">{t('mean')}</th>
        </tr>
      </thead>
      <tbody className="divide-y divide-border-divider border-border-divider border-t">
        {rows.map((row) => (
          <tr key={row.id} className="relative hover:bg-surface-hover">
            <td className="px-5 py-2.5">
              <Link
                href={queryHref(projectId, row.id, scope)}
                className="line-clamp-2 break-all font-mono text-fg text-mono-sm after:absolute after:inset-0"
                title={row.query}
              >
                {row.query}
              </Link>
            </td>
            <td className="py-2.5 pr-4 max-sm:hidden">
              <ShareBar share={row.impact} />
            </td>
            <td className="py-2.5 text-right text-fg-secondary tabular-nums">
              {format.number(row.calls, 'compact')}
            </td>
            <td className="px-5 py-2.5 text-right text-fg-secondary tabular-nums">
              {formatSpanDuration(row.mean_ms)}
            </td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

import type { MetricsOverview, MetricTrend } from '@rustrak/client';
import { BarsChart, Figure, FigureStrip } from '@rustrak/ui';
import type { ReactNode } from 'react';
import { useFormatter } from 'use-intl';
import { change, topMetrics } from '@/features/metric/model/metric-view';
import { useRelativeTime } from '@/shared/i18n/use-now';
import { useTranslations } from '@/shared/i18n/use-translations';
import { Link } from '@/shared/ui/components/link';
import { useBucketLabel } from '@/shared/ui/hooks/use-bucket-label';
import { useStableFormatter } from '@/shared/ui/hooks/use-stable-formatter';

/*
 * The metrics page's overview, laid out as the performance page's: figures
 * against the window before, how the samples came in, the busiest metrics.
 */

/**
 * The window in four figures: how many metrics sent, how many samples a
 * minute and in all, each against the window before, and when the last
 * came.
 */
export function MetricsFigures({
  overview,
  windowHours,
}: {
  overview: MetricsOverview;
  windowHours: number;
}) {
  const t = useTranslations('metrics');
  const format = useFormatter();
  const relativeTime = useRelativeTime();
  const { current, previous } = overview;
  const minutes = windowHours * 60;

  const vsPrevious = (now: number, then: number) => {
    const moved = change(now, then);
    if (moved === null) return t('overview.noPrevious');
    return t('overview.vsPrevious', {
      change: format.number(moved, {
        style: 'percent',
        maximumFractionDigits: 0,
        signDisplay: 'exceptZero',
      }),
    });
  };

  const last = current.last_seen ? new Date(current.last_seen) : null;
  const figures: [string, ReactNode, ReactNode][] = [
    [
      t('overview.metrics'),
      format.number(current.metrics),
      vsPrevious(current.metrics, previous.metrics),
    ],
    [
      t('overview.samplesPerMinute'),
      format.number(current.samples / minutes, { maximumFractionDigits: 2 }),
      vsPrevious(current.samples, previous.samples),
    ],
    [
      t('overview.samples'),
      format.number(current.samples, 'compact'),
      vsPrevious(current.samples, previous.samples),
    ],
    [
      t('overview.lastSample'),
      last ? (
        <span title={format.dateTime(last, 'dateTime')}>
          {relativeTime(last)}
        </span>
      ) : (
        '—'
      ),
      null,
    ],
  ];

  return (
    <FigureStrip className="grid-cols-2 xl:grid-cols-4">
      {figures.map(([label, value, note]) => (
        <Figure key={label} label={label} value={value} footnote={note} />
      ))}
    </FigureStrip>
  );
}

/** The samples per bucket, stacked by the type of metric that sent them. */
export function SamplesChart({ overview }: { overview: MetricsOverview }) {
  const t = useTranslations('metrics');
  const format = useFormatter();
  const label = useBucketLabel(overview.interval_seconds >= 86_400);
  return (
    <BarsChart
      data={overview.series.map((p) => ({
        t: new Date(p.bucket).getTime(),
        counter: p.counter,
        gauge: p.gauge,
        distribution: p.distribution,
      }))}
      series={[
        { key: 'counter', label: t('types.counter'), color: 'var(--chart-1)' },
        { key: 'gauge', label: t('types.gauge'), color: 'var(--chart-2)' },
        {
          key: 'distribution',
          label: t('types.distribution'),
          color: 'var(--chart-3)',
        },
      ]}
      xKey="t"
      integer
      height={220}
      formatX={label}
      formatY={(v) => format.number(v, 'compact')}
      label={t('overview.samplesChart')}
    />
  );
}

/**
 * The metrics that sent the most samples, as the performance overview lists
 * its queries: each with its share of all samples, opening its page.
 */
export function TopMetrics({
  trends,
  href,
}: {
  trends: MetricTrend[];
  href: (metric: MetricTrend) => string;
}) {
  const t = useTranslations('metrics');
  const format = useStableFormatter();
  const top = topMetrics(trends, 5);
  if (top.length === 0) {
    return <p className="py-6 text-fg-muted text-meta">{t('emptyWindow')}</p>;
  }
  return (
    <ol className="flex flex-col">
      {top.map(({ trend, samples, share }) => (
        <li key={`${trend.metric_type}:${trend.name}:${trend.unit}`}>
          <Link
            href={href(trend)}
            className="flex items-center gap-3 rounded-md px-2 py-1.5 hover:bg-surface-hover"
          >
            <span className="flex min-w-0 flex-1 items-baseline gap-2">
              <span className="truncate font-mono text-fg text-mono">
                {trend.name}
              </span>
              <span className="shrink-0 text-fg-subtle text-meta">
                {t(`types.${trend.metric_type}`)}
              </span>
            </span>
            <span className="h-1.5 w-24 shrink-0 overflow-hidden rounded-pill bg-surface-chip max-sm:hidden">
              <span
                className="block h-full rounded-pill bg-chart-1"
                style={{ width: `${Math.max(share * 100, 1.5)}%` }}
              />
            </span>
            <span className="w-11 shrink-0 text-right text-fg-secondary text-meta tabular-nums">
              {format.number(share, {
                style: 'percent',
                maximumFractionDigits: share < 0.1 ? 1 : 0,
              })}
            </span>
            <span className="w-16 shrink-0 text-right text-fg-secondary text-meta tabular-nums">
              {format.number(samples, 'compact')}
            </span>
          </Link>
        </li>
      ))}
    </ol>
  );
}

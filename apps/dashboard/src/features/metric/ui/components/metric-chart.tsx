import type { MetricAggregate, MetricTimeseries } from '@rustrak/client';
import { BarsChart, TimeSeriesChart } from '@rustrak/ui';
import { useFormatter } from 'use-intl';
import {
  type ChartKind,
  chartRows,
  keepsUnit,
  unitSuffix,
} from '@/features/metric/model/metric-view';
import { useTranslations } from '@/shared/i18n/use-translations';
import { useBucketLabel } from '@/shared/ui/hooks/use-bucket-label';

/**
 * One metric's aggregates over the window: a line per aggregate and group, in
 * the fixed categorical order, so a group keeps its colour across reads.
 * A bucket with nothing to aggregate is a break in the line, not a zero.
 */
export function MetricChart({
  timeseries,
  name,
  aggregates,
  unit,
  kind = 'area',
}: {
  timeseries: MetricTimeseries;
  name: string;
  aggregates: MetricAggregate[];
  unit: string | null;
  /** Areas over time, or a bar per bucket, side by side per series. */
  kind?: ChartKind;
}) {
  const t = useTranslations('metrics');
  const format = useFormatter();
  const bucketLabel = useBucketLabel(timeseries.interval_seconds >= 86_400);
  const rows = chartRows(timeseries);
  const suffix = aggregates.every(keepsUnit) ? unitSuffix(unit) : '';
  const grouped = timeseries.series.some((s) => s.group !== null);
  const series = timeseries.series.map((s, i) => ({
    key: rows.keys[i] ?? `s${i}`,
    // The aggregate when there are several, the group when split by one.
    label: [
      (aggregates.length > 1 || !grouped) && t(`aggregates.${s.aggregate}`),
      grouped && (s.group ?? t('noValue')),
    ]
      .filter(Boolean)
      .join(' · '),
  }));

  const Chart = kind === 'bars' ? BarsChart : TimeSeriesChart;
  return (
    <Chart
      data={rows.data}
      series={series}
      xKey="t"
      height={160}
      stacked={false}
      integer={aggregates.every((a) => a === 'count')}
      formatX={bucketLabel}
      formatY={(value) =>
        `${format.number(value, 'compact')}${suffix ? ` ${suffix}` : ''}`
      }
      label={t('chartOf', {
        aggregate: aggregates.map((a) => t(`aggregates.${a}`)).join(', '),
        name,
      })}
    />
  );
}

import type { MetricSummary } from '@rustrak/client';
import {
  createDataTableColumnHelper,
  DataTable,
  type DataTableQuery,
  EnvironmentIcon,
  MetricsIcon,
  QueryBar,
  type QueryField,
  Sparkline,
  useDataTable,
} from '@rustrak/ui';
import { type ReactNode, useMemo } from 'react';
import { METRIC_TYPES, metricId } from '@/features/metric/model/metric-view';
import { useTranslations } from '@/shared/i18n/use-translations';
import { RelativeTime } from '@/shared/ui/components/relative-time';
import { useStableFormatter } from '@/shared/ui/hooks/use-stable-formatter';

const column = createDataTableColumnHelper<MetricSummary>();

/** One empty list, so the table's data is stable while the first page loads. */
const NO_METRICS: MetricSummary[] = [];

/**
 * The metrics the SDKs sent in the window, Sentry's metric picker as a
 * table: which one and of what type, its unit, how many samples the window
 * holds and when the last came. A row opens the metric.
 */
export function MetricsTable({
  metrics,
  total,
  query,
  onQueryChange,
  loading,
  onOpen,
  environments,
  period,
  trends,
}: {
  /** Absent while the first page loads: the table draws skeleton rows. */
  metrics?: MetricSummary[];
  total: number;
  query: DataTableQuery;
  onQueryChange: (
    updater: (previous: DataTableQuery) => DataTableQuery,
  ) => void;
  loading: boolean;
  onOpen: (metric: MetricSummary) => void;
  /** For the query bar's `environment:` suggestions. */
  environments: string[];
  /** The window, beside the query bar; none when the page header has it. */
  period: ReactNode;
  /** Each metric's samples per bucket, by `metricId`, for its activity. */
  trends: Map<string, number[]>;
}) {
  const t = useTranslations('metrics');
  const format = useStableFormatter();

  const columns = useMemo(
    () =>
      column.columns([
        column.accessor('name', {
          id: 'name',
          header: t('columns.metric'),
          enableHiding: false,
          cell: ({ row }) => (
            <div className="flex min-w-0 items-baseline gap-2">
              <span className="truncate font-mono text-fg text-mono-sm">
                {row.original.name}
              </span>
              <span className="shrink-0 text-fg-subtle text-meta">
                {t(`types.${row.original.metric_type}`)}
              </span>
            </div>
          ),
          meta: { label: t('columns.metric') },
        }),
        column.accessor('unit', {
          id: 'unit',
          header: t('columns.unit'),
          enableSorting: false,
          cell: ({ getValue }) => (
            <span className="truncate text-fg-secondary">
              {getValue() ?? '—'}
            </span>
          ),
          meta: { label: t('columns.unit'), width: 128 },
        }),
        column.display({
          id: 'activity',
          header: t('columns.activity'),
          cell: ({ row }) => {
            const counts = trends.get(metricId(row.original));
            return counts?.length ? (
              <Sparkline
                values={counts}
                label={t('columns.activity')}
                className="h-6 w-full"
              />
            ) : null;
          },
          meta: { label: t('columns.activity'), width: 120, drop: 1 },
        }),
        column.accessor('count', {
          id: 'count',
          header: t('columns.samples'),
          sortDescFirst: true,
          cell: ({ getValue }) => (
            <span className="text-fg-secondary tabular-nums">
              {format.number(getValue(), 'compact')}
            </span>
          ),
          meta: {
            label: t('columns.samples'),
            width: 104,
            align: 'end',
            mobile: true,
          },
        }),
        column.accessor('last_seen', {
          id: 'last_seen',
          header: t('columns.lastSeen'),
          sortDescFirst: true,
          cell: ({ getValue }) => (
            <span className="text-fg-subtle">
              <RelativeTime at={getValue()} />
            </span>
          ),
          meta: { label: t('columns.lastSeen'), width: 136, align: 'end' },
        }),
      ]),
    [t, format, trends],
  );

  const fields = useMemo<QueryField[]>(
    () => [
      {
        key: 'type',
        label: t('columns.type'),
        icon: MetricsIcon,
        variant: 'options',
        options: METRIC_TYPES.map((type) => ({
          value: type,
          label: t(`types.${type}`),
        })),
      },
      {
        key: 'environment',
        label: t('detail.environment'),
        icon: EnvironmentIcon,
        variant: 'options',
        multiple: false,
        options: environments.map((value) => ({ value, label: value })),
      },
    ],
    [environments, t],
  );

  const table = useDataTable({
    data: metrics ?? NO_METRICS,
    columns,
    rowCount: total,
    query,
    onQueryChange,
    getRowId: metricId,
    storageKey: 'metrics',
  });

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-3">
      {/* Narrow, the bar takes a row and the window the next. */}
      <div className="flex flex-wrap items-center gap-2">
        <QueryBar
          className="min-w-0 max-sm:basis-full"
          fields={fields}
          filters={query.filters}
          search={query.search}
          placeholder={t('searchList')}
          onChange={(next) =>
            onQueryChange((previous) => ({
              ...previous,
              filters: next.filters,
              search: next.search,
              pagination: { ...previous.pagination, pageIndex: 0 },
            }))
          }
        />
        <div className="flex min-w-0 flex-1 items-center gap-2 sm:flex-none">
          {period}
        </div>
      </div>
      <DataTable
        table={table}
        loading={!metrics || loading}
        className="min-h-0 flex-1"
        onRowClick={(row) => onOpen(row.original)}
        empty={{ title: t('emptyWindow') }}
      />
    </div>
  );
}

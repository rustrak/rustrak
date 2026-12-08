import type {
  QueryStatsResponse,
  TransactionsListQueriesResponse,
} from '@rustrak/client';
import {
  createDataTableColumnHelper,
  DataTable,
  type DataTableQuery,
  EnvironmentIcon,
  QueryBar,
  type QueryField,
  useDataTable,
} from '@rustrak/ui';
import { useMemo } from 'react';
import { useTranslations } from '@/shared/i18n/use-translations';
import { useDuration } from '@/shared/ui/hooks/use-duration';
import { useStableFormatter } from '@/shared/ui/hooks/use-stable-formatter';

const column = createDataTableColumnHelper<QueryStatsResponse>();

/** One empty list, so the table's data is stable while the first page loads. */
const NO_QUERIES: QueryStatsResponse[] = [];

/**
 * The window's database queries by shape, ranked by their share of the time
 * spent in the database by default, or by runs, average or slowest run: the
 * share carries the one bar, as on the endpoints table.
 */
export function QueriesTable({
  page,
  query,
  onQueryChange,
  loading,
  onOpen,
  environments,
}: {
  /** Absent while the first page loads: the table draws skeleton rows. */
  page?: TransactionsListQueriesResponse;
  query: DataTableQuery;
  onQueryChange: (
    updater: (previous: DataTableQuery) => DataTableQuery,
  ) => void;
  loading: boolean;
  onOpen: (row: QueryStatsResponse) => void;
  /** For the query bar's `environment:` suggestions. */
  environments: string[];
}) {
  const t = useTranslations('performance.queries');
  const tTable = useTranslations('performance.table');
  const format = useStableFormatter();
  const duration = useDuration();

  const columns = useMemo(() => {
    const figure = { align: 'end' as const };
    const ranked = { asc: tTable('least'), desc: tTable('most') };
    return column.columns([
      column.accessor('shape', {
        id: 'query',
        header: t('columns.query'),
        enableHiding: false,
        enableSorting: false,
        cell: ({ getValue }) => (
          <span
            className="block truncate font-mono text-fg text-mono"
            title={getValue()}
          >
            {getValue()}
          </span>
        ),
        meta: { label: t('columns.query') },
      }),
      column.accessor('time_share', {
        id: 'time_spent',
        header: t('columns.timeSpent'),
        sortDescFirst: true,
        cell: ({ getValue }) => (
          <span className="flex w-full items-center gap-2">
            <span className="h-1.5 min-w-0 flex-1 overflow-hidden rounded-pill bg-surface-chip">
              <span
                className="block h-full rounded-pill bg-chart-1"
                style={{ width: `${Math.max(getValue() * 100, 1.5)}%` }}
              />
            </span>
            <span className="w-11 shrink-0 text-right text-fg-secondary text-meta tabular-nums">
              {format.number(getValue(), {
                style: 'percent',
                maximumFractionDigits: getValue() < 0.1 ? 1 : 0,
              })}
            </span>
          </span>
        ),
        meta: { label: t('columns.timeSpent'), width: 168, sortLabels: ranked },
      }),
      column.accessor('count', {
        id: 'count',
        header: t('columns.runs'),
        sortDescFirst: true,
        cell: ({ getValue }) => (
          <span className="text-fg-secondary tabular-nums">
            {format.number(getValue(), 'compact')}
          </span>
        ),
        meta: {
          label: t('columns.runs'),
          width: 120,
          mobile: true,
          sortLabels: ranked,
          ...figure,
        },
      }),
      column.accessor('avg_ms', {
        id: 'avg',
        header: t('columns.avg'),
        sortDescFirst: true,
        cell: ({ getValue }) => (
          <span className="text-fg-secondary tabular-nums">
            {duration(getValue())}
          </span>
        ),
        meta: {
          label: t('columns.avg'),
          width: 92,
          mobile: true,
          sortLabels: ranked,
          ...figure,
        },
      }),
      column.accessor('max_ms', {
        id: 'max',
        header: t('columns.max'),
        sortDescFirst: true,
        cell: ({ getValue }) => (
          <span className="text-fg-secondary tabular-nums">
            {duration(getValue())}
          </span>
        ),
        meta: {
          label: t('columns.max'),
          width: 104,
          sortLabels: ranked,
          ...figure,
        },
      }),
      column.accessor('total_ms', {
        id: 'total',
        header: t('columns.total'),
        enableSorting: false,
        cell: ({ getValue }) => (
          <span className="text-fg-secondary tabular-nums">
            {duration(getValue())}
          </span>
        ),
        meta: { label: t('columns.total'), width: 136, ...figure },
      }),
    ]);
  }, [t, tTable, format, duration]);

  const fields = useMemo<QueryField[]>(
    () => [
      {
        key: 'environment',
        label: t('environment'),
        icon: EnvironmentIcon,
        variant: 'options',
        options: environments.map((value) => ({ value, label: value })),
      },
    ],
    [environments, t],
  );

  const table = useDataTable({
    data: page?.items ?? NO_QUERIES,
    columns,
    rowCount: page?.total_count ?? 0,
    query,
    onQueryChange,
    getRowId: (row) => row.group,
    storageKey: 'queries',
  });

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-3">
      {/* In a row, as on the endpoints table: in the column the bar would
          grow to fill its height. */}
      <div className="flex items-center gap-2">
        <QueryBar
          className="min-w-0"
          fields={fields}
          filters={query.filters}
          search={query.search}
          placeholder={t('search')}
          onChange={(next) =>
            onQueryChange((previous) => ({
              ...previous,
              filters: next.filters,
              search: next.search,
              pagination: { ...previous.pagination, pageIndex: 0 },
            }))
          }
        />
      </div>
      <DataTable
        table={table}
        loading={!page || loading}
        className="min-h-0 flex-1"
        onRowClick={(row) => onOpen(row.original)}
        empty={{ title: t('emptyWindow') }}
      />
    </div>
  );
}

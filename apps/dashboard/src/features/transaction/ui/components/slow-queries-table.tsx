import type {
  PerformanceListQueriesResponse,
  SlowQuery,
} from '@rustrak/client';
import {
  createDataTableColumnHelper,
  DataTable,
  type DataTableQuery,
  EnvironmentIcon,
  formatSpanDuration,
  QueryBar,
  type QueryField,
  useDataTable,
} from '@rustrak/ui';
import { type ReactNode, useMemo } from 'react';
import { useTranslations } from 'use-intl';
import { ShareBar } from '@/features/transaction/ui/components/share-bar';
import { useStableFormatter } from '@/shared/ui/hooks/use-stable-formatter';

const column = createDataTableColumnHelper<SlowQuery>();

/** One empty list, so the table's data is stable while the first page loads. */
const NO_QUERIES: SlowQuery[] = [];

/**
 * The database statements by shape, ranked by their share of the window's
 * database time. The first column says which statement, the second how much
 * of the time it takes, with the one bar; the rest are figures.
 */
export function SlowQueriesTable({
  page,
  query,
  onQueryChange,
  loading,
  onOpen,
  environments,
  period,
}: {
  /** Absent while the first page loads: the table draws skeleton rows. */
  page?: PerformanceListQueriesResponse;
  query: DataTableQuery;
  onQueryChange: (
    updater: (previous: DataTableQuery) => DataTableQuery,
  ) => void;
  loading: boolean;
  onOpen: (row: SlowQuery) => void;
  /** For the query bar's `environment:` suggestions. */
  environments: string[];
  /** The window, beside the query bar. */
  period: ReactNode;
}) {
  const t = useTranslations('performance');
  const format = useStableFormatter();

  const columns = useMemo(() => {
    const duration = (ms: number) => (
      <span className="text-fg-secondary tabular-nums">
        {formatSpanDuration(ms)}
      </span>
    );
    const figure = { align: 'end' as const };
    // The server ranks from the most down; both directions read the same.
    const desc = { asc: t('table.most'), desc: t('table.most') };

    return column.columns([
      column.accessor('query', {
        id: 'query',
        header: t('queries.columns.query'),
        enableHiding: false,
        enableSorting: false,
        cell: ({ getValue }) => (
          <span
            className="line-clamp-2 whitespace-normal break-all font-mono text-fg text-mono-sm"
            title={getValue()}
          >
            {getValue()}
          </span>
        ),
        meta: { label: t('queries.columns.query') },
      }),
      column.accessor('impact', {
        id: 'impact',
        header: t('queries.columns.impact'),
        sortDescFirst: true,
        cell: ({ getValue }) => <ShareBar share={getValue()} />,
        meta: {
          label: t('queries.columns.impact'),
          width: 168,
          sortLabels: desc,
        },
      }),
      column.accessor('calls', {
        id: 'throughput',
        header: t('columns.calls'),
        sortDescFirst: true,
        cell: ({ row }) => (
          <span
            className="text-fg-secondary tabular-nums"
            title={t('detail.perMinute', {
              rate: format.number(row.original.per_minute, {
                maximumFractionDigits: 2,
              }),
            })}
          >
            {format.number(row.original.calls, 'compact')}
          </span>
        ),
        meta: {
          label: t('columns.calls'),
          width: 96,
          mobile: true,
          sortLabels: desc,
          ...figure,
        },
      }),
      column.accessor('mean_ms', {
        id: 'mean',
        header: t('queries.columns.mean'),
        sortDescFirst: true,
        cell: ({ getValue }) => duration(getValue()),
        meta: {
          label: t('queries.columns.mean'),
          width: 92,
          mobile: true,
          sortLabels: desc,
          ...figure,
        },
      }),
      column.accessor('max_ms', {
        id: 'max',
        header: t('queries.columns.max'),
        sortDescFirst: true,
        cell: ({ getValue }) => duration(getValue()),
        meta: {
          label: t('queries.columns.max'),
          width: 92,
          sortLabels: desc,
          ...figure,
        },
      }),
    ]);
  }, [t, format]);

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
    getRowId: (row) => row.id,
    storageKey: 'slow-queries',
  });

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-3">
      <div className="flex flex-wrap items-center gap-2">
        <QueryBar
          className="min-w-0 max-sm:basis-full"
          fields={fields}
          filters={query.filters}
          search={query.search}
          placeholder={t('queries.search')}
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
        loading={!page || loading}
        className="min-h-0 flex-1"
        onRowClick={(row) => onOpen(row.original)}
        empty={{ title: t('queries.empty') }}
      />
    </div>
  );
}

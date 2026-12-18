import type {
  Replay,
  ReplayFacets,
  ReplaysListResponse,
} from '@rustrak/client';
import {
  createDataTableColumnHelper,
  DataTable,
  DataTableColumnsButton,
  type DataTableQuery,
  EnvironmentIcon,
  formatClock,
  QueryBar,
  type QueryField,
  useDataTable,
} from '@rustrak/ui';
import { useMemo } from 'react';
import { replayHref } from '@/features/replay/lib/href';
import { useTranslations } from '@/shared/i18n/use-translations';
import { RelativeTime } from '@/shared/ui/components/relative-time';
import { useRouter } from '@/shared/ui/hooks/use-router';
import { useStableFormatter } from '@/shared/ui/hooks/use-stable-formatter';

const column = createDataTableColumnHelper<Replay>();

/** One empty list, so the table's data is stable while the first page loads. */
const NO_REPLAYS: Replay[] = [];

/** A count that stands out in its colour once it is not zero. */
function count(value: number, tone: string) {
  return (
    <span className={value === 0 ? 'text-fg-ghost' : `${tone} tabular-nums`}>
      {value}
    </span>
  );
}

/** How much happened in it, out of 10. */
function Activity({ score }: { score: number }) {
  return (
    <span
      role="img"
      aria-label={`${score}/10`}
      title={`${score}/10`}
      className="flex h-3 items-end gap-px"
    >
      {Array.from({ length: 10 }, (_, i) => (
        <span
          key={i}
          className={`h-full w-1 rounded-xs ${i < score ? 'bg-fg-secondary' : 'bg-border-divider'}`}
        />
      ))}
    </span>
  );
}

function quiet(value: string | null) {
  return value ? (
    <span className="truncate text-fg-secondary">{value}</span>
  ) : (
    <span className="text-fg-ghost">–</span>
  );
}

/** A project's replays: when each started, how long it ran, what failed. */
export function ReplaysTable({
  projectId,
  page,
  query,
  onQueryChange,
  loading,
  facets,
}: {
  projectId: number;
  /** Absent while the first page loads: the table draws skeleton rows. */
  page?: ReplaysListResponse;
  query: DataTableQuery;
  onQueryChange: (
    updater: (previous: DataTableQuery) => DataTableQuery,
  ) => void;
  loading: boolean;
  /** What the bar's filters offer; nothing while it loads. */
  facets?: ReplayFacets;
}) {
  const t = useTranslations('replays');
  const format = useStableFormatter();
  const router = useRouter();

  const columns = useMemo(
    () =>
      column.columns([
        column.accessor('started_at', {
          id: 'replay',
          header: t('columns.replay'),
          enableHiding: false,
          // Who, then where and when, as Sentry's list reads.
          cell: ({ row }) => (
            <div className="flex min-w-0 flex-col gap-0.5 py-1">
              <span className="truncate font-medium text-value">
                {row.original.user ?? t('anonymous')}
              </span>
              <span className="truncate text-fg-subtle text-meta">
                <span
                  title={format.dateTime(
                    new Date(row.original.started_at),
                    'dateTime',
                  )}
                >
                  <RelativeTime at={row.original.started_at} />
                </span>
                {row.original.url ? (
                  <span className="font-mono"> · {row.original.url}</span>
                ) : null}
              </span>
            </div>
          ),
          meta: {
            label: t('columns.replay'),
            sortLabels: { asc: t('oldest'), desc: t('newest') },
          },
        }),
        column.accessor('os', {
          id: 'os',
          header: t('columns.os'),
          cell: ({ getValue }) => quiet(getValue()),
          meta: { label: t('columns.os'), width: 120 },
        }),
        column.accessor('browser', {
          id: 'browser',
          header: t('columns.browser'),
          cell: ({ getValue }) => quiet(getValue()),
          meta: { label: t('columns.browser'), width: 140 },
        }),
        column.accessor('duration', {
          id: 'duration',
          header: t('columns.duration'),
          cell: ({ getValue }) => (
            <span className="text-fg-secondary tabular-nums">
              {formatClock(getValue())}
            </span>
          ),
          meta: {
            label: t('columns.duration'),
            numeric: true,
            width: 104,
            align: 'end',
            mobile: true,
          },
        }),
        column.accessor('count_dead_clicks', {
          id: 'dead',
          header: t('columns.deadClicks'),
          cell: ({ getValue }) => count(getValue(), 'text-sev-warning-fg'),
          meta: {
            label: t('columns.deadClicks'),
            numeric: true,
            width: 116,
            align: 'end',
          },
        }),
        column.accessor('count_rage_clicks', {
          id: 'rage',
          header: t('columns.rageClicks'),
          cell: ({ getValue }) => count(getValue(), 'text-sev-error-fg'),
          meta: {
            label: t('columns.rageClicks'),
            numeric: true,
            width: 116,
            align: 'end',
          },
        }),
        column.accessor('count_errors', {
          id: 'errors',
          header: t('columns.errors'),
          cell: ({ getValue }) => {
            const errors = getValue();
            return (
              <span
                className={
                  errors === 0
                    ? 'text-fg-ghost'
                    : 'text-sev-error-fg tabular-nums'
                }
              >
                {format.number(errors, 'compact')}
              </span>
            );
          },
          meta: {
            label: t('columns.errors'),
            numeric: true,
            width: 92,
            align: 'end',
          },
        }),
        column.accessor('activity', {
          id: 'activity',
          header: t('columns.activity'),
          cell: ({ getValue }) => <Activity score={getValue()} />,
          meta: { label: t('columns.activity'), numeric: true, width: 104 },
        }),
      ]),
    [t, format],
  );

  const fields = useMemo<QueryField[]>(
    () => [
      {
        key: 'has',
        label: t('has.label'),
        variant: 'options',
        options: [
          { value: 'errors', label: t('has.errors') },
          { value: 'dead_clicks', label: t('has.deadClicks') },
          { value: 'rage_clicks', label: t('has.rageClicks') },
        ],
      },
      {
        key: 'browser',
        label: t('columns.browser'),
        variant: 'options',
        options: (facets?.browser ?? []).map((value) => ({
          value,
          label: value,
        })),
      },
      {
        key: 'os',
        label: t('columns.os'),
        variant: 'options',
        options: (facets?.os ?? []).map((value) => ({ value, label: value })),
      },
      {
        key: 'release',
        label: t('release'),
        variant: 'options',
        options: (facets?.release ?? []).map((value) => ({
          value,
          label: value,
        })),
      },
      {
        key: 'environment',
        label: t('environment'),
        icon: EnvironmentIcon,
        variant: 'options',
        options: (facets?.environment ?? []).map((value) => ({
          value,
          label: value,
        })),
      },
      { key: 'duration', label: t('durationSeconds'), variant: 'range' },
      { key: 'errors', label: t('columns.errors'), variant: 'range' },
      { key: 'dead', label: t('columns.deadClicks'), variant: 'range' },
      { key: 'rage', label: t('columns.rageClicks'), variant: 'range' },
    ],
    [facets, t],
  );

  const table = useDataTable({
    data: page?.items ?? NO_REPLAYS,
    columns,
    rowCount: page?.total_count ?? 0,
    query,
    onQueryChange,
    getRowId: (replay) => replay.id,
    storageKey: 'replays',
  });

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-3">
      <div className="flex flex-wrap items-center gap-2">
        <QueryBar
          className="min-w-0 max-sm:basis-full"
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
        <DataTableColumnsButton table={table} />
      </div>
      <DataTable
        table={table}
        loading={!page || loading}
        className="min-h-0 flex-1"
        onRowClick={(row) =>
          router.push(replayHref(projectId, row.original.id))
        }
        empty={{ title: t('emptyPage') }}
      />
    </div>
  );
}

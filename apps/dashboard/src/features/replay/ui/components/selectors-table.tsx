import type { ReplaySelector, ReplaysSelectorsResponse } from '@rustrak/client';
import {
  createDataTableColumnHelper,
  DataTable,
  type DataTableQuery,
  useDataTable,
} from '@rustrak/ui';
import { useMemo } from 'react';
import { useTranslations } from '@/shared/i18n/use-translations';
import { useRouter } from '@/shared/ui/hooks/use-router';

const column = createDataTableColumnHelper<ReplaySelector>();

const NO_SELECTORS: ReplaySelector[] = [];

/** The replays a dead click on this element was recorded in. */
function selectorReplaysHref(projectId: number, selector: string) {
  return `/projects/${projectId}/replays?selector=${encodeURIComponent(selector)}`;
}

/**
 * The elements of a project's pages clicks went unanswered on, the most dead
 * clicks first: where users expected something and nothing happened.
 */
export function SelectorsTable({
  projectId,
  page,
  query,
  onQueryChange,
  loading,
}: {
  projectId: number;
  page?: ReplaysSelectorsResponse;
  query: DataTableQuery;
  onQueryChange: (
    updater: (previous: DataTableQuery) => DataTableQuery,
  ) => void;
  loading: boolean;
}) {
  const t = useTranslations('replays');
  const router = useRouter();
  const columns = useMemo(
    () =>
      column.columns([
        column.accessor('dom_element', {
          id: 'element',
          header: t('columns.element'),
          enableHiding: false,
          enableSorting: false,
          cell: ({ getValue }) => (
            <span className="truncate font-mono text-value">{getValue()}</span>
          ),
          meta: { label: t('columns.element') },
        }),
        column.accessor('count_dead_clicks', {
          id: 'dead',
          header: t('columns.deadClicks'),
          enableSorting: false,
          cell: ({ getValue }) => (
            <span className="text-sev-warning-fg tabular-nums">
              {getValue()}
            </span>
          ),
          meta: {
            label: t('columns.deadClicks'),
            width: 120,
            align: 'end',
            mobile: true,
          },
        }),
        column.accessor('count_rage_clicks', {
          id: 'rage',
          header: t('columns.rageClicks'),
          enableSorting: false,
          cell: ({ getValue }) => (
            <span
              className={
                getValue() === 0
                  ? 'text-fg-ghost'
                  : 'text-sev-error-fg tabular-nums'
              }
            >
              {getValue()}
            </span>
          ),
          meta: { label: t('columns.rageClicks'), width: 120, align: 'end' },
        }),
      ]),
    [t],
  );
  const table = useDataTable({
    data: page?.items ?? NO_SELECTORS,
    columns,
    rowCount: page?.total_count ?? 0,
    query,
    onQueryChange,
    getRowId: (selector) => selector.dom_element,
    storageKey: 'replay-selectors',
  });
  return (
    <DataTable
      table={table}
      loading={!page || loading}
      className="min-h-0 flex-1"
      onRowClick={(row) =>
        router.push(selectorReplaysHref(projectId, row.original.dom_element))
      }
      empty={{
        title: t('selectors.empty.title'),
        description: t('selectors.empty.description'),
      }}
    />
  );
}

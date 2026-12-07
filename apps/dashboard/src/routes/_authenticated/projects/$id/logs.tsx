import type { LogResponse, LogsVolumeResponse } from '@rustrak/client';
import {
  Button,
  CloseIcon,
  EmptyState,
  Page,
  PageHeader,
  Skeleton,
  Text,
} from '@rustrak/ui';
import {
  noop,
  type UseQueryResult,
  useQuery,
  useSuspenseQuery,
} from '@tanstack/react-query';
import { createFileRoute, Navigate } from '@tanstack/react-router';
import { useDeferredValue } from 'react';
import { logQueries } from '@/features/log/api/queries';
import { LOG_LEVELS } from '@/features/log/model/log-view';
import { LogDetail } from '@/features/log/ui/components/log-detail';
import { LogList } from '@/features/log/ui/components/log-list';
import {
  LogSearch,
  type LogSearchValue,
} from '@/features/log/ui/components/log-search';
import { LogVolume } from '@/features/log/ui/components/log-volume';
import { projectQueries } from '@/features/project/api/queries';
import { savedViewQueries } from '@/features/saved-view/api/queries';
import { SavedViews } from '@/features/saved-view/ui/components/saved-views';
import { useEntryView } from '@/features/saved-view/ui/hooks/use-entry-view';
import type { ApiError } from '@/shared/api/query';
import { useTranslations } from '@/shared/i18n/use-translations';
import {
  apiPeriod,
  lastPeriod,
  PERIOD_CHOICES,
  type PeriodChoice,
  periodChoice,
} from '@/shared/lib/period';
import {
  searchOneOf,
  searchPage,
  searchString,
} from '@/shared/lib/search-params';
import { PageLoading } from '@/shared/ui/components/page-loading';
import {
  EnvironmentSegment,
  PeriodSegment,
} from '@/shared/ui/components/period-filter';
import { ScopeBar } from '@/shared/ui/components/scope-bar';
import { useShortcuts } from '@/shared/ui/hooks/use-shortcuts';

const PAGE_SIZE = 50;

interface LogsReadSearch {
  q?: string;
  level?: (typeof LOG_LEVELS)[number];
  trace?: string;
  environment?: string;
  period?: PeriodChoice;
  page?: number;
}

/**
 * The page's reads for a URL, built once for the loader and the page so both
 * name the same cache entries.
 */
function logReads(projectId: number, search: LogsReadSearch) {
  const period = search.period ?? lastPeriod.read(periodChoice);
  const filters = {
    query: search.q,
    level: search.level,
    trace_id: search.trace,
    environment: search.environment,
    period: apiPeriod(period),
  };
  return {
    list: logQueries.list(projectId, {
      ...filters,
      page: search.page ?? 1,
      per_page: PAGE_SIZE,
    }),
    volume: logQueries.volume(projectId, filters),
  };
}

/** A new search starts over at the newest line, with nothing open. */
type Narrowing = LogSearchValue & {
  period?: PeriodChoice;
  environment?: string;
};

const narrowed =
  (next: Narrowing) =>
  <S extends object>(prev: S) => ({
    ...prev,
    ...next,
    page: undefined,
    selected: undefined,
  });

/**
 * Logs: the lines the SDKs send, newest first.
 *
 * What every log explorer converged on, at the size of this one: a search
 * bar that takes free text for the message and `level:` and `trace:` keys,
 * the environment and the window beside it, the volume stacked by level
 * above the lines, and a line opened in place under its row, as Sentry's
 * log table does -- j and k to move, Esc to close. Everything is in the URL,
 * so a line can be linked to.
 */
/** The address as typed search; a saved view's text goes through it too. */
function validateLogsSearch(search: Record<string, unknown>) {
  return {
    q: searchString(search.q),
    level: searchOneOf(search.level, LOG_LEVELS),
    trace: searchString(search.trace),
    environment: searchString(search.environment),
    period: searchOneOf(search.period, PERIOD_CHOICES),
    page: searchPage(search.page),
    selected: searchString(search.selected),
  };
}

export const Route = createFileRoute('/_authenticated/projects/$id/logs')({
  validateSearch: validateLogsSearch,
  loaderDeps: ({ search }) => ({
    q: search.q,
    level: search.level,
    trace: search.trace,
    environment: search.environment,
    period: search.period,
    page: search.page,
  }),
  // The page waits for the project and the lines. The chart is read on its
  // own: a volume that fails leaves the lines readable.
  loader: ({ context: { queryClient }, params, deps }) => {
    const projectId = params.id;
    const reads = logReads(projectId, deps);
    void queryClient.query(reads.list).catch(noop);
    void queryClient.query(reads.volume).catch(noop);
    void queryClient.query(projectQueries.environments(projectId)).catch(noop);
    void queryClient.query(logQueries.attributes(projectId)).catch(noop);
    void queryClient
      .query(savedViewQueries.list(projectId, 'logs'))
      .catch(noop);
  },
  pendingComponent: LogsLoading,
  component: LogsPage,
});

/**
 * The lines follow the address a beat behind: a new search or page keeps the
 * current lines on screen, dimmed, until the next ones are in. What is
 * deferred is the loader's deps, not the whole search, so opening a line
 * (`selected`) never dims the list. The controls and the open line read the
 * live address.
 */
function LogsPage() {
  const t = useTranslations('projectPages');
  const tLogs = useTranslations('logs');
  const live = Route.useSearch();
  // The router keeps the deps object while they are equal, so the two only
  // differ while a new read is on its way.
  const liveDeps = Route.useLoaderDeps();
  const search = useDeferredValue(liveDeps);
  const navigate = Route.useNavigate();
  const isPending = search !== liveDeps;
  const { id: projectId } = Route.useParams();
  const period = search.period ?? lastPeriod.read(periodChoice);
  const page = search.page ?? 1;
  const reads = logReads(projectId, search);
  const { data: project } = useSuspenseQuery(projectQueries.detail(projectId));
  const { data: logs } = useSuspenseQuery(reads.list);
  const volume = useQuery(reads.volume);

  const items = logs.items;
  const selection = useSelectedLog(projectId, items, live.selected);
  const current = selection.log;

  // Opening a line is not leaving the page: the router's scroll restoration
  // would put the list back where it was and undo the line keeping its place.
  const select = (selected: string | undefined) =>
    navigate({
      search: (prev) => ({ ...prev, selected }),
      replace: true,
      resetScroll: false,
    });

  const step = (by: number) => {
    const at = current ? items.indexOf(current) + by : 0;
    const next = items[at];
    if (next) select(next.id);
  };

  useShortcuts({
    j: () => step(1),
    k: () => step(-1),
    Escape: () => select(undefined),
  });

  // The address less the open line: a view is what is asked for.
  const asked = { ...live, selected: undefined };
  const entry = useEntryView(projectId, 'logs', live, validateLogsSearch);
  if (entry) {
    return (
      <Navigate
        to="/projects/$id/logs"
        params={{ id: projectId }}
        search={entry}
        replace
      />
    );
  }

  const filtered = isNarrowed(search);
  // A linked line newer ones have pushed off the page opens above them.
  const offPage = current && !items.includes(current) ? current : undefined;
  const detail = current ? (
    <LogDetail
      key={current.id}
      log={current}
      onTrace={(trace) => navigate({ search: narrowed({ trace }) })}
      onEnvironment={(environment) =>
        navigate({ search: narrowed({ environment }) })
      }
    />
  ) : null;
  const howToSend = t.rich('logs.emptyDescription', {
    code: (chunks) => <code className="font-mono">{chunks}</code>,
  });

  return (
    <div className="flex h-full flex-col">
      <title>{t('logs.meta.title', { project: project.name })}</title>
      <PageHeader
        title={t('logs.title')}
        summary={[project.name, tLogs('count', { count: logs.total_count })]}
        actions={
          <SavedViews
            projectId={projectId}
            page="logs"
            search={asked}
            onApply={(next) => navigate({ search: validateLogsSearch(next) })}
          />
        }
      />

      {logs.total_count === 0 && !filtered && period === 'all' ? (
        <EmptyState title={t('logs.emptyTitle')} description={howToSend} />
      ) : (
        <Page scroll={false}>
          <LogsFilters projectId={projectId} />

          <VolumePanel volume={volume} />

          <LineFailed
            show={selection.failed}
            onClose={() => select(undefined)}
          />

          {offPage ? (
            // Bounded and scrolling: the page itself does not scroll, so a
            // line with many attributes would otherwise be cut off.
            <div className="max-h-1/2 shrink-0 overflow-y-auto rounded-lg border border-border bg-panel">
              <LogDetail
                key={offPage.id}
                log={offPage}
                onTrace={(trace) => navigate({ search: narrowed({ trace }) })}
                onEnvironment={(environment) =>
                  navigate({ search: narrowed({ environment }) })
                }
                onClose={() => select(undefined)}
              />
            </div>
          ) : null}

          <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden rounded-xl border border-border-subtle bg-panel">
            <LogList
              logs={logs}
              search={search.q ?? ''}
              selectedId={current?.id}
              detail={offPage ? null : detail}
              // Nothing narrows it, so the window holds no logs: say how to
              // send some, in words that fit "none lately" as well as "none".
              emptyHint={filtered ? undefined : howToSend}
              page={page}
              isPending={isPending}
              onSelect={(id) => select(id === current?.id ? undefined : id)}
              onPageChange={(next) =>
                navigate({
                  search: (prev) => ({
                    ...prev,
                    page: next === 1 ? undefined : next,
                    selected: undefined,
                  }),
                })
              }
            />
          </div>
        </Page>
      )}
    </div>
  );
}

/** Whether anything but the window narrows the lines. */
function isNarrowed(search: LogsReadSearch) {
  return Boolean(
    search.q || search.level || search.trace || search.environment,
  );
}

/**
 * The same page while the project and the lines load: the search and the
 * window already work, the chart and the lines are outlines.
 */
function LogsLoading() {
  const t = useTranslations('projectPages');
  const { id } = Route.useParams();
  const search = Route.useSearch();
  // Not subscribed: an observer that unmounts mid-flight cancels the
  // loader's request, and the page would ask again.
  const volume = useQuery({
    ...logReads(id, search).volume,
    enabled: false,
    subscribed: false,
  });

  return (
    <PageLoading>
      <div className="flex h-full flex-col">
        <PageHeader
          title={t('logs.title')}
          summary={[<Skeleton key="summary" className="h-4 w-40" />]}
        />
        <Page scroll={false}>
          <LogsFilters projectId={id} held />
          <VolumePanel volume={volume} />
          <ul className="min-h-0 flex-1 divide-y divide-border-divider overflow-hidden rounded-lg border border-border bg-panel">
            {Array.from({ length: 12 }, (_, line) => (
              // Placeholder lines have no identity beyond their position.
              // react-doctor-disable-next-line react-doctor/no-array-index-as-key
              <li key={line} className="flex items-center gap-3 py-2 pr-4 pl-2">
                <Skeleton className="h-4 w-0.75 rounded-pill" />
                <Skeleton className="h-3 w-10" />
                <Skeleton className="h-3 w-24" />
                <Skeleton className="h-3 flex-1" />
              </li>
            ))}
          </ul>
        </Page>
      </div>
    </PageLoading>
  );
}

/**
 * The search bar, the environment and the window, reading and writing the
 * live address. In the skeleton (`held`) the environments are not asked for:
 * an observer that unmounts mid-flight cancels the loader's request.
 */
function LogsFilters({
  projectId,
  held = false,
}: {
  projectId: number;
  held?: boolean;
}) {
  const search = Route.useSearch();
  const navigate = Route.useNavigate();
  const narrow = (next: Narrowing) => navigate({ search: narrowed(next) });
  const environments =
    useQuery({
      ...projectQueries.environments(projectId),
      enabled: !held,
      subscribed: !held,
    }).data ?? [];

  return (
    // Narrow, the bar takes a row and the scopes the next.
    <div className="flex flex-wrap items-center gap-2">
      <LogSearch
        projectId={projectId}
        value={{ q: search.q, level: search.level, trace: search.trace }}
        onChange={narrow}
      />
      <ScopeBar>
        <EnvironmentSegment
          environments={environments}
          environment={search.environment}
          onChange={(environment) => narrow({ environment })}
        />
        <PeriodSegment
          period={search.period ?? lastPeriod.read(periodChoice)}
          onChange={(next) => narrow({ period: next })}
        />
      </ScopeBar>
    </div>
  );
}

/**
 * The volume above the lines, or a line saying it failed: the chart failing
 * never takes the lines with it. On a phone the lines need the height more
 * than the chart does.
 */
function VolumePanel({
  volume,
}: {
  volume: UseQueryResult<LogsVolumeResponse, ApiError>;
}) {
  const tLogs = useTranslations('logs');
  if (volume.data?.length === 0) return null;
  return (
    <div className="shrink-0 rounded-lg border border-border bg-panel px-2 pt-3 pb-1 max-sm:hidden">
      {volume.data ? (
        <LogVolume points={volume.data} />
      ) : volume.isError ? (
        <Text variant="meta" tone="subtle" className="px-2 pb-2">
          {tLogs('volumeFailed')}
        </Text>
      ) : (
        // The chart's height while it loads, so the lines do not jump.
        <div className="h-[120px]" />
      )}
    </div>
  );
}

/** The open line, or that the one the address names could not be read. */
interface Selection {
  log: LogResponse | undefined;
  failed: boolean;
}

/**
 * The line `?selected=` names: from the page when it is on it, fetched on its
 * own when newer lines have pushed it off, so a linked line still opens.
 */
function useSelectedLog(
  projectId: number,
  items: LogResponse[],
  selected: string | undefined,
): Selection {
  const onPage = items.find((log) => log.id === selected);
  const fetched = useQuery({
    ...logQueries.detail(projectId, selected ?? ''),
    enabled: selected !== undefined && !onPage,
  });
  if (onPage) return { log: onPage, failed: false };
  if (selected === undefined) return { log: undefined, failed: false };
  return { log: fetched.data, failed: fetched.isError };
}

/**
 * A linked line that could not be read, said above the list rather than in
 * the pane: the list stays whole on a phone, and closing it clears the link.
 */
function LineFailed({ show, onClose }: { show: boolean; onClose: () => void }) {
  const tLogs = useTranslations('logs');
  if (!show) return null;
  return (
    <div className="flex shrink-0 items-center justify-between gap-2 rounded-lg border border-border bg-panel py-1 pr-1 pl-3">
      <Text variant="meta" tone="subtle">
        {tLogs('lineFailed')}
      </Text>
      <Button
        variant="ghost"
        size="sm"
        icon={CloseIcon}
        aria-label={tLogs('close')}
        onClick={onClose}
      />
    </div>
  );
}

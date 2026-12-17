import type { ProjectResponse, Replay, ReplayError } from '@rustrak/client';
import { formatClock, Page, PageHeader, Skeleton } from '@rustrak/ui';
import { noop, useSuspenseQuery } from '@tanstack/react-query';
import { createFileRoute } from '@tanstack/react-router';
import { useMemo } from 'react';
import { projectQueries } from '@/features/project/api/queries';
import { replayQueries } from '@/features/replay/api/queries';
import { replayEvents } from '@/features/replay/lib/recording';
import { ReplayActions } from '@/features/replay/ui/components/replay-actions';
import { ReplayView } from '@/features/replay/ui/components/replay-view';
import { startIfAllowed } from '@/shared/api/permissions';
import { useTranslations } from '@/shared/i18n/use-translations';
import { searchPage } from '@/shared/lib/search-params';
import { PageLoading } from '@/shared/ui/components/page-loading';
import { RelativeTime } from '@/shared/ui/components/relative-time';
import { usePermissions } from '@/shared/ui/hooks/use-permissions';

/** One replay, played back. */
export const Route = createFileRoute(
  '/_authenticated/projects/$id/replays/$replayId',
)({
  // `?t=` opens on that second, as a shared link to a moment does.
  validateSearch: (search: Record<string, unknown>) => ({
    t: searchPage(search.t),
  }),
  loader: ({ context: { queryClient }, params }) => {
    void queryClient
      .query(replayQueries.detail(params.id, params.replayId))
      .catch(noop);
    void queryClient
      .query(replayQueries.recording(params.id, params.replayId))
      .catch(noop);
    startIfAllowed(
      queryClient,
      (p) => p.can('issues', 'read', params.id),
      () =>
        void queryClient
          .query(replayQueries.errors(params.id, params.replayId))
          .catch(noop),
    );
  },
  pendingComponent: ReplayLoading,
  component: ReplayPage,
});

function ReplayPage() {
  const projectId = Route.useParams().id;
  return usePermissions().can('issues', 'read', projectId) ? (
    <ReplayWithErrors />
  ) : (
    <PlayedReplay errors={NO_ERRORS} />
  );
}

const NO_ERRORS: ReplayError[] = [];

/** Separate so its read is only made by who may see issues. */
function ReplayWithErrors() {
  const { id: projectId, replayId } = Route.useParams();
  const { data: errors } = useSuspenseQuery(
    replayQueries.errors(projectId, replayId),
  );
  return <PlayedReplay errors={errors} />;
}

function PlayedReplay({ errors }: { errors: ReplayError[] }) {
  const { id: projectId, replayId } = Route.useParams();
  const { data: project } = useSuspenseQuery(projectQueries.detail(projectId));
  const { data: replay } = useSuspenseQuery(
    replayQueries.detail(projectId, replayId),
  );
  const { data: segments } = useSuspenseQuery(
    replayQueries.recording(projectId, replayId),
  );
  const { t } = Route.useSearch();
  const events = useMemo(
    () => replayEvents(segments, replay),
    [segments, replay],
  );

  return (
    <ReplayScreen project={project} replay={replay}>
      <ReplayView
        key={replay.id}
        projectId={projectId}
        replay={replay}
        events={events}
        errors={errors}
        startAt={t}
      />
    </ReplayScreen>
  );
}

function ReplayLoading() {
  return (
    <PageLoading>
      <ReplayScreen>
        <Skeleton className="m-page-gutter min-h-80 flex-1" />
      </ReplayScreen>
    </PageLoading>
  );
}

function ReplayScreen({
  project,
  replay,
  children,
}: {
  project?: ProjectResponse;
  replay?: Replay;
  children: React.ReactNode;
}) {
  const t = useTranslations('replays');
  // The rage ones are counted among the dead.
  const deadOnly = replay
    ? replay.count_dead_clicks - replay.count_rage_clicks
    : 0;
  return (
    <div className="flex h-full flex-col">
      {project && replay ? (
        <title>
          {t('meta.detailTitle', {
            replay: replay.id.slice(0, 8),
            project: project.name,
          })}
        </title>
      ) : null}
      <PageHeader
        className="pt-5 pb-4"
        title={replay ? (replay.user ?? t('anonymous')) : t('title')}
        summary={
          replay
            ? [
                <RelativeTime key="at" at={replay.started_at} />,
                formatClock(replay.duration),
                <Trouble key="errors" count={replay.count_errors}>
                  {t('errorCount', { count: replay.count_errors })}
                </Trouble>,
                replay.count_rage_clicks > 0 ? (
                  <Trouble key="rage" count={replay.count_rage_clicks}>
                    {t('rageClickCount', { count: replay.count_rage_clicks })}
                  </Trouble>
                ) : null,
                deadOnly > 0 ? t('deadClickCount', { count: deadOnly }) : null,
                [replay.browser, replay.os].filter(Boolean).join(' · ') || null,
                replay.release,
                replay.environment,
              ]
            : [<Skeleton key="summary" className="h-4 w-48" />]
        }
        actions={
          project && replay ? (
            <ReplayActions projectId={project.id} replayId={replay.id} />
          ) : null
        }
      />
      <Page scroll={false} className="p-0">
        {children}
      </Page>
    </div>
  );
}

/** A count of what went wrong, red once there is any. */
function Trouble({
  count,
  children,
}: {
  count: number;
  children: React.ReactNode;
}) {
  return (
    <span className={count > 0 ? 'text-sev-error-fg' : undefined}>
      {children}
    </span>
  );
}

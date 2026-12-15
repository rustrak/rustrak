import type { ProjectResponse, UptimeMonitorResponse } from '@rustrak/client';
import {
  Button,
  EmptyState,
  NewIcon,
  Page,
  PageHeader,
  Skeleton,
} from '@rustrak/ui';
import { noop, useSuspenseQuery } from '@tanstack/react-query';
import { createFileRoute } from '@tanstack/react-router';
import { newAlertHref } from '@/features/alert/model/rule-summary';
import { projectQueries } from '@/features/project/api/queries';
import { uptimeQueries } from '@/features/uptime/api/queries';
import { newUptimeHref } from '@/features/uptime/lib/href';
import { NewUptimeAlert } from '@/features/uptime/ui/components/new-uptime-alert';
import { UptimeList } from '@/features/uptime/ui/components/uptime-list';
import { useTranslations } from '@/shared/i18n/use-translations';
import { Link } from '@/shared/ui/components/link';
import { PageLoading } from '@/shared/ui/components/page-loading';
import { usePermissionsLater } from '@/shared/ui/hooks/use-permissions';

/** Uptime: every URL the server requests for the project, and how it is. */
export const Route = createFileRoute('/_authenticated/projects/$id/uptime/')({
  loader: ({ context: { queryClient }, params }) => {
    void queryClient.query(uptimeQueries.list(params.id)).catch(noop);
  },
  pendingComponent: UptimeLoading,
  component: UptimePage,
});

function UptimePage() {
  const { id: projectId } = Route.useParams();
  const { data: project } = useSuspenseQuery(projectQueries.detail(projectId));
  const { data: monitors } = useSuspenseQuery(uptimeQueries.list(projectId));
  return <UptimeScreen project={project} monitors={monitors} />;
}

function UptimeLoading() {
  return (
    <PageLoading>
      <UptimeScreen />
    </PageLoading>
  );
}

function UptimeScreen({
  project,
  monitors,
}: {
  project?: ProjectResponse;
  monitors?: UptimeMonitorResponse[];
}) {
  const t = useTranslations('uptime');
  const { id: projectId } = Route.useParams();
  const newHref = usePermissionsLater().can('uptime', 'create', projectId)
    ? newUptimeHref(projectId)
    : undefined;
  const down =
    monitors?.filter(
      (m) => m.status === 'active' && m.uptime_status === 'failed',
    ).length ?? 0;
  const newButton = newHref ? (
    <Button variant="primary" icon={NewIcon} render={<Link href={newHref} />}>
      {t('newMonitor')}
    </Button>
  ) : null;

  return (
    <div className="flex h-full flex-col">
      {project ? (
        <title>{t('meta.listTitle', { project: project.name })}</title>
      ) : null}
      <PageHeader
        title={t('title')}
        summary={
          project && monitors
            ? [
                project.name,
                t('count', { count: monitors.length }),
                down > 0 ? (
                  <span className="text-sev-error-fg">
                    {t('downCount', { count: down })}
                  </span>
                ) : null,
              ]
            : [<Skeleton key="summary" className="h-4 w-56" />]
        }
        actions={
          <>
            <NewUptimeAlert
              projectId={projectId}
              href={newAlertHref(
                projectId,
                ['new_issue', 'regression', 'resolved'],
                'uptime_domain_failure',
              )}
            />
            {newButton}
          </>
        }
      />
      {monitors?.length === 0 ? (
        <EmptyState
          title={t('empty.title')}
          description={t('empty.description')}
        />
      ) : (
        <Page>
          <UptimeList projectId={projectId} monitors={monitors} />
        </Page>
      )}
    </div>
  );
}

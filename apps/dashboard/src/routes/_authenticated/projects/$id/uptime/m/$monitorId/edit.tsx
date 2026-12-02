import { PageHeader, Skeleton } from '@rustrak/ui';
import { noop, useSuspenseQuery } from '@tanstack/react-query';
import { createFileRoute } from '@tanstack/react-router';
import { uptimeQueries } from '@/features/uptime/api/queries';
import { uptimeHref } from '@/features/uptime/lib/href';
import {
  UptimeForm,
  UptimeFormSkeleton,
} from '@/features/uptime/ui/components/uptime-form';
import { useTranslations } from '@/shared/i18n/use-translations';
import { NotAuthorized } from '@/shared/ui/components/not-authorized';
import { PageLoading } from '@/shared/ui/components/page-loading';
import { usePageTrail } from '@/shared/ui/hooks/use-page-trail';
import { usePermissions } from '@/shared/ui/hooks/use-permissions';

export const Route = createFileRoute(
  '/_authenticated/projects/$id/uptime/m/$monitorId/edit',
)({
  loader: ({ context: { queryClient }, params }) => {
    void queryClient
      .query(uptimeQueries.detail(params.id, params.monitorId))
      .catch(noop);
  },
  pendingComponent: EditUptimeLoading,
  component: EditUptimePage,
});

function EditUptimePage() {
  const t = useTranslations('uptime');
  const { id: projectId, monitorId } = Route.useParams();
  const canUpdate = usePermissions().can('uptime', 'update', projectId);
  const { data: monitor } = useSuspenseQuery(
    uptimeQueries.detail(projectId, monitorId),
  );
  usePageTrail([
    { label: monitor.name, href: uptimeHref(projectId, monitor.id) },
    { label: t('actions.edit') },
  ]);

  return (
    <div className="flex h-full flex-col">
      <title>{t('meta.editTitle', { monitor: monitor.name })}</title>
      <PageHeader
        title={t('form.editTitle', { monitor: monitor.name })}
        summary={[t('form.editDescription')]}
      />
      <div className="flex-1 overflow-auto px-4 py-6 md:px-8">
        <div className="mx-auto max-w-5xl">
          {canUpdate ? (
            // Another monitor is another form: its values are read once.
            <UptimeForm
              key={monitor.id}
              projectId={projectId}
              monitor={monitor}
            />
          ) : (
            <NotAuthorized />
          )}
        </div>
      </div>
    </div>
  );
}

function EditUptimeLoading() {
  const t = useTranslations('uptime');
  return (
    <PageLoading>
      <div className="flex h-full flex-col">
        <PageHeader
          title={<Skeleton className="h-7 w-64 max-w-full" />}
          summary={[t('form.editDescription')]}
        />
        <div className="flex-1 overflow-auto px-4 py-6 md:px-8">
          <div className="mx-auto max-w-5xl">
            <UptimeFormSkeleton />
          </div>
        </div>
      </div>
    </PageLoading>
  );
}

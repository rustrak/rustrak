import { PageHeader } from '@rustrak/ui';
import { useQuery } from '@tanstack/react-query';
import { createFileRoute } from '@tanstack/react-router';
import { projectQueries } from '@/features/project/api/queries';
import {
  UptimeForm,
  UptimeFormSkeleton,
} from '@/features/uptime/ui/components/uptime-form';
import { useTranslations } from '@/shared/i18n/use-translations';
import { NotAuthorized } from '@/shared/ui/components/not-authorized';
import { PageLoading } from '@/shared/ui/components/page-loading';
import { usePageTrail } from '@/shared/ui/hooks/use-page-trail';
import { usePermissions } from '@/shared/ui/hooks/use-permissions';

export const Route = createFileRoute('/_authenticated/projects/$id/uptime/new')(
  {
    pendingComponent: NewUptimeLoading,
    component: NewUptimePage,
  },
);

function NewUptimePage() {
  const t = useTranslations('uptime');
  const { id: projectId } = Route.useParams();
  const project = useQuery(projectQueries.detail(projectId)).data;
  const canCreate = usePermissions().can('uptime', 'create', projectId);
  usePageTrail([{ label: t('form.newTitle') }]);

  return (
    <div className="flex h-full flex-col">
      {project ? (
        <title>{t('meta.newTitle', { project: project.name })}</title>
      ) : null}
      <PageHeader
        title={t('form.newTitle')}
        summary={[t('form.newDescription')]}
      />
      <div className="flex-1 overflow-auto px-4 py-6 md:px-8">
        <div className="mx-auto max-w-5xl">
          {canCreate ? (
            // Another project is another form: a draft never moves with it.
            <UptimeForm key={projectId} projectId={projectId} />
          ) : (
            <NotAuthorized />
          )}
        </div>
      </div>
    </div>
  );
}

function NewUptimeLoading() {
  const t = useTranslations('uptime');
  return (
    <PageLoading>
      <div className="flex h-full flex-col">
        <PageHeader
          title={t('form.newTitle')}
          summary={[t('form.newDescription')]}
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

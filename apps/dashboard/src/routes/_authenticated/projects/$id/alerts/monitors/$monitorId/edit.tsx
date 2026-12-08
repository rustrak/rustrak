import { PageHeader } from '@rustrak/ui';
import { noop, useQuery, useSuspenseQuery } from '@tanstack/react-query';
import { createFileRoute } from '@tanstack/react-router';
import { metricQueries } from '@/features/metric/api/queries';
import { monitorsHref } from '@/features/metric/lib/href';
import { formFromMonitor } from '@/features/metric/model/metric-monitor';
import { MetricMonitorEditor } from '@/features/metric/ui/components/metric-monitor-editor';
import { projectQueries } from '@/features/project/api/queries';
import { startIfAllowed } from '@/shared/api/permissions';
import { useTranslations } from '@/shared/i18n/use-translations';
import { NotAuthorized } from '@/shared/ui/components/not-authorized';
import { PageLoading } from '@/shared/ui/components/page-loading';
import { usePageTrail } from '@/shared/ui/hooks/use-page-trail';
import { usePermissions } from '@/shared/ui/hooks/use-permissions';
import { useRouter } from '@/shared/ui/hooks/use-router';

/** The metrics a monitor can be made of: what the last 90 days hold. */
const MONITOR_METRICS = { period: '90d' };

/** A metric monitor's form, filled in; saving goes back to the monitors. */
export const Route = createFileRoute(
  '/_authenticated/projects/$id/alerts/monitors/$monitorId/edit',
)({
  loader: ({ context: { queryClient }, params }) => {
    const projectId = params.id;
    startIfAllowed(
      queryClient,
      (p) =>
        p.can('monitors', 'update', projectId) &&
        p.can('metrics', 'read', projectId),
      () => {
        void queryClient
          .query(metricQueries.monitor(projectId, params.monitorId))
          .catch(noop);
        void queryClient
          .query(metricQueries.list(projectId, MONITOR_METRICS))
          .catch(noop);
      },
    );
    startIfAllowed(
      queryClient,
      (p) => p.can('issues', 'read', projectId),
      () => {
        void queryClient
          .query(projectQueries.environments(projectId))
          .catch(noop);
      },
    );
  },
  pendingComponent: EditMonitorLoading,
  component: EditMonitorPage,
});

function EditMonitorPage() {
  const projectId = Route.useParams().id;
  const permissions = usePermissions();
  return permissions.can('monitors', 'update', projectId) &&
    permissions.can('metrics', 'read', projectId) ? (
    <EditMonitor projectId={projectId} />
  ) : (
    <NotAuthorized />
  );
}

/** Separate so its reads are only made by who may change the monitor. */
function EditMonitor({ projectId }: { projectId: number }) {
  const t = useTranslations('metrics');
  const { monitorId } = Route.useParams();
  const router = useRouter();
  const { data: monitor } = useSuspenseQuery(
    metricQueries.monitor(projectId, monitorId),
  );
  const { data: metrics } = useSuspenseQuery(
    metricQueries.list(projectId, MONITOR_METRICS),
  );
  const canReadIssues = usePermissions().can('issues', 'read', projectId);
  const environments =
    useQuery({
      ...projectQueries.environments(projectId),
      enabled: canReadIssues,
    }).data ?? [];
  usePageTrail([{ label: monitor.name }]);

  return (
    <div className="flex h-full flex-col">
      <title>{monitor.name}</title>
      <PageHeader
        title={t('monitors.form.editTitle')}
        summary={[monitor.name]}
      />
      <MetricMonitorEditor
        key={monitor.id}
        projectId={projectId}
        monitor={monitor}
        initial={formFromMonitor(monitor)}
        metrics={metrics}
        environments={environments}
        onSaved={() => router.push(monitorsHref(projectId))}
        onCancel={() => router.push(monitorsHref(projectId))}
      />
    </div>
  );
}

function EditMonitorLoading() {
  const t = useTranslations('metrics');
  return (
    <PageLoading>
      <div className="flex h-full flex-col">
        <PageHeader title={t('monitors.form.editTitle')} />
      </div>
    </PageLoading>
  );
}

import type { AlertType, MetricAggregate } from '@rustrak/client';
import { PageHeader } from '@rustrak/ui';
import { noop, useQuery, useSuspenseQuery } from '@tanstack/react-query';
import { createFileRoute } from '@tanstack/react-router';
import { alertQueries } from '@/features/alert/api/queries';
import {
  alertTypes,
  defaultAlertTypes,
} from '@/features/alert/model/alert-types';
import { alertHref, alertsHref } from '@/features/alert/model/rule-summary';
import {
  RuleEditor,
  RuleEditorSkeleton,
} from '@/features/alert/ui/components/rule-editor/rule-editor';
import { metricQueries } from '@/features/metric/api/queries';
import { monitorsHref, newMonitorHref } from '@/features/metric/lib/href';
import { newMonitorForm } from '@/features/metric/model/metric-monitor';
import { AGGREGATES } from '@/features/metric/model/metric-view';
import { MetricMonitorEditor } from '@/features/metric/ui/components/metric-monitor-editor';
import { projectQueries } from '@/features/project/api/queries';
import { startIfAllowed } from '@/shared/api/permissions';
import { useTranslations } from '@/shared/i18n/use-translations';
import { issueTypes } from '@/shared/lib/rule-conditions';
import {
  searchOneOf,
  searchSomeOf,
  searchString,
} from '@/shared/lib/search-params';
import { NotAuthorized } from '@/shared/ui/components/not-authorized';
import { PageLoading } from '@/shared/ui/components/page-loading';
import { usePageTrail } from '@/shared/ui/hooks/use-page-trail';
import { usePermissions } from '@/shared/ui/hooks/use-permissions';
import { useRouter } from '@/shared/ui/hooks/use-router';

const AGGREGATE_CHOICES = [
  ...new Set(Object.values(AGGREGATES).flat()),
] as MetricAggregate[];

/**
 * A new alert; `?type=` picks the triggers it starts on, a comma list, and `?issueType=` the
 * issues it is about, as the uptime pages open it. `metric_monitor`
 * is a metric monitor, which the metrics page opens with its query in
 * `metric`, `agg`, `q` and `environment`.
 */
export const Route = createFileRoute('/_authenticated/projects/$id/alerts/new')(
  {
    validateSearch: (search: Record<string, unknown>) => ({
      // Alone: a threshold on a metric has the monitor's own form, not a rule's.
      type:
        search.type === 'metric_monitor'
          ? search.type
          : searchSomeOf(search.type, alertTypes),
      issueType: searchOneOf(search.issueType, issueTypes),
      metric: searchString(search.metric),
      agg: searchOneOf(search.agg, AGGREGATE_CHOICES),
      q: searchString(search.q),
      environment: searchString(search.environment),
    }),
    loaderDeps: ({ search }) => ({ type: search.type }),
    loader: ({ context: { queryClient }, params, deps }) => {
      const projectId = params.id;
      if (deps.type === 'metric_monitor') {
        startIfAllowed(
          queryClient,
          (p) =>
            p.can('monitors', 'create', projectId) &&
            p.can('metrics', 'read', projectId),
          () =>
            void queryClient
              .query(metricQueries.list(projectId, MONITOR_METRICS))
              .catch(noop),
        );
      }
      startIfAllowed(
        queryClient,
        (p) => p.can('alert-rules', 'create', projectId),
        () => void queryClient.query(alertQueries.integrations()).catch(noop),
      );
      startIfAllowed(
        queryClient,
        (p) => p.can('issues', 'read', projectId),
        () =>
          void queryClient
            .query(projectQueries.environments(projectId))
            .catch(noop),
      );
    },
    pendingComponent: NewAlertLoading,
    component: NewAlertPage,
  },
);

/** The metrics a monitor can be made of: what the last 90 days hold. */
const MONITOR_METRICS = { period: '90d' };

function NewAlertPage() {
  const projectId = Route.useParams().id;
  const { type } = Route.useSearch();
  const permissions = usePermissions();
  if (type === 'metric_monitor') {
    return permissions.can('monitors', 'create', projectId) &&
      permissions.can('metrics', 'read', projectId) ? (
      <NewMetricMonitor projectId={projectId} />
    ) : (
      <NotAuthorized />
    );
  }
  return permissions.can('alert-rules', 'create', projectId) ? (
    <NewAlert projectId={projectId} />
  ) : (
    <NotAuthorized />
  );
}

/** A new metric monitor, on the query it was opened with. */
function NewMetricMonitor({ projectId }: { projectId: number }) {
  const tMetrics = useTranslations('metrics');
  const search = Route.useSearch();
  const router = useRouter();
  const { data: metrics } = useSuspenseQuery(
    metricQueries.list(projectId, MONITOR_METRICS),
  );
  const canReadIssues = usePermissions().can('issues', 'read', projectId);
  const environments =
    useQuery({
      ...projectQueries.environments(projectId),
      enabled: canReadIssues,
    }).data ?? [];
  usePageTrail([{ label: tMetrics('monitors.form.title') }]);

  return (
    <div className="flex h-full flex-col">
      <title>{tMetrics('monitors.form.title')}</title>
      <PageHeader
        title={tMetrics('monitors.form.title')}
        summary={[tMetrics('monitors.form.description')]}
      />
      <MetricMonitorEditor
        projectId={projectId}
        initial={newMonitorForm(search)}
        metrics={metrics}
        environments={environments}
        onSaved={() => router.push(monitorsHref(projectId))}
        onCancel={() => router.push(alertsHref(projectId))}
      />
    </div>
  );
}

/** Separate so its reads are only made by who may create an alert. */
function NewAlert({ projectId }: { projectId: number }) {
  const t = useTranslations('alerts');
  const { type, issueType } = Route.useSearch();
  const router = useRouter();
  const { data: integrations } = useSuspenseQuery(alertQueries.integrations());
  const permissions = usePermissions();
  // Only choices: without `issues:read` an environment is typed by hand.
  const canReadIssues = permissions.can('issues', 'read', projectId);
  // A metric monitor reads a metric: both permissions.
  const canCreateMonitors =
    permissions.can('monitors', 'create', projectId) &&
    permissions.can('metrics', 'read', projectId);
  const environments =
    useQuery({
      ...projectQueries.environments(projectId),
      enabled: canReadIssues,
    }).data ?? [];
  usePageTrail([{ label: t('overview.new') }]);

  return (
    <div className="flex h-full flex-col">
      <title>{t('overview.newMetaTitle')}</title>
      <PageHeader
        title={t('overview.new')}
        summary={[t('overview.newSummary')]}
      />
      <RuleEditor
        projectId={projectId}
        rule={null}
        initialTypes={(type?.split(',') as AlertType[]) ?? defaultAlertTypes}
        initialIssueType={issueType}
        metricMonitorHref={
          canCreateMonitors ? newMonitorHref(projectId) : undefined
        }
        integrations={integrations}
        environments={environments}
        onSaved={(rule) => router.push(alertHref(projectId, rule.id))}
        onCancel={() => router.push(alertsHref(projectId))}
      />
    </div>
  );
}

function NewAlertLoading() {
  const t = useTranslations('alerts');
  usePageTrail([{ label: t('overview.new') }]);
  return (
    <PageLoading>
      <div className="flex h-full flex-col">
        <title>{t('overview.newMetaTitle')}</title>
        <PageHeader
          title={t('overview.new')}
          summary={[t('overview.newSummary')]}
        />
        <RuleEditorSkeleton />
      </div>
    </PageLoading>
  );
}

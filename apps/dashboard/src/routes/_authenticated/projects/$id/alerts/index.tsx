import type {
  AlertHistory,
  AlertIntegration,
  AlertRuleResponse,
  MetricMonitor,
  ProjectResponse,
} from '@rustrak/client';
import {
  Button,
  IntegrationsIcon,
  NewIcon,
  Page,
  PageHeader,
  Skeleton,
  Tab,
  TabList,
  Tabs,
  Text,
} from '@rustrak/ui';
import {
  noop,
  type UseQueryResult,
  useMutation,
  useQuery,
  useSuspenseQuery,
} from '@tanstack/react-query';
import { createFileRoute } from '@tanstack/react-router';
import { toast } from 'sonner';
import { alertMutations } from '@/features/alert/api/mutations';
import { alertQueries } from '@/features/alert/api/queries';
import {
  alertHref,
  channelsHref,
  newAlertHref,
} from '@/features/alert/model/rule-summary';
import { HistoryTable } from '@/features/alert/ui/components/alert-history';
import {
  AlertStarters,
  RulesTable,
} from '@/features/alert/ui/components/rule-list';
import { metricQueries } from '@/features/metric/api/queries';
import { monitorEditHref, newMonitorHref } from '@/features/metric/lib/href';
import { MetricMonitorsTable } from '@/features/metric/ui/components/metric-monitors-table';
import { projectQueries } from '@/features/project/api/queries';
import type { ApiError } from '@/shared/api/query';
import { useTranslations } from '@/shared/i18n/use-translations';
import { searchOneOf } from '@/shared/lib/search-params';
import { Link } from '@/shared/ui/components/link';
import { PageLoading } from '@/shared/ui/components/page-loading';
import { QueryState } from '@/shared/ui/components/query-state';
import { usePermissionsLater } from '@/shared/ui/hooks/use-permissions';
import { useToastFailure } from '@/shared/ui/hooks/use-toast-failure';

const VIEWS = ['rules', 'monitors', 'deliveries'] as const;
const HISTORY = { limit: 100 };

/**
 * Alerts: every rule of the project as a table, and every delivery they
 * made as another, one tab each. Rules are independent: new issues can go by
 * email with one set of filters and to Slack with another.
 */
export const Route = createFileRoute('/_authenticated/projects/$id/alerts/')({
  validateSearch: (search: Record<string, unknown>) => ({
    view: searchOneOf(search.view, VIEWS),
  }),
  // The deliveries are read on both tabs: their own, and the failures counted
  // in the header of the rules tab.
  loaderDeps: ({ search }) => ({ view: search.view }),
  loader: ({ context: { queryClient }, params, deps }) => {
    const projectId = params.id;
    if (deps.view === 'monitors') {
      void queryClient.query(metricQueries.monitors(projectId)).catch(noop);
    }
    void queryClient.query(alertQueries.ruleList(projectId)).catch(noop);
    void queryClient.query(alertQueries.integrations()).catch(noop);
    void queryClient
      .query(alertQueries.history(projectId, HISTORY))
      .catch(noop);
  },
  pendingComponent: AlertsLoading,
  component: AlertsPage,
});

/**
 * The page suspends on the rules and channels: an empty fallback would draw
 * "no alert rules yet" over an outage. The deliveries arrive on their own.
 */
function AlertsPage() {
  const { id: projectId } = Route.useParams();
  const { data: project } = useSuspenseQuery(projectQueries.detail(projectId));
  const { data: rules } = useSuspenseQuery(alertQueries.ruleList(projectId));
  const { data: integrations } = useSuspenseQuery(alertQueries.integrations());

  return (
    <AlertsScreen project={project} rules={rules} integrations={integrations} />
  );
}

function AlertsLoading() {
  return (
    <PageLoading>
      <AlertsScreen />
    </PageLoading>
  );
}

/** The header's line: the project, its active rules and failed deliveries. */
function summary(
  t: ReturnType<typeof useTranslations<'alerts'>>,
  failed: number,
  project?: ProjectResponse,
  rules?: AlertRuleResponse[],
) {
  if (!(project && rules)) {
    return [<Skeleton key="summary" className="h-4 w-56" />];
  }
  return [
    project.name,
    t('overview.activeCount', {
      count: rules.filter((r) => r.is_enabled).length,
    }),
    failed > 0 ? (
      <span key="failed" className="text-sev-error-fg">
        {t('overview.failedCount', { count: failed })}
      </span>
    ) : null,
  ];
}

/**
 * Metric monitors are monitors over a metric: the API asks for both
 * permissions, and so does their tab. The page around it also reads the
 * rules, so reaching it at all takes `alert-rules:read` (the nav's gate).
 */
function canMetricMonitors(
  permissions: ReturnType<typeof usePermissionsLater>,
  action: 'read' | 'create',
  projectId: number,
) {
  return (
    permissions.can('metrics', 'read', projectId) &&
    permissions.can('monitors', action, projectId)
  );
}

function AlertsScreen({
  project,
  rules,
  integrations,
}: {
  project?: ProjectResponse;
  rules?: AlertRuleResponse[];
  integrations?: AlertIntegration[];
}) {
  const t = useTranslations('alerts');
  const toastFailure = useToastFailure();
  const { id: projectId } = Route.useParams();
  const { view = 'rules' } = Route.useSearch();
  const navigate = Route.useNavigate();
  // The skeleton reads nothing: an observer that unmounts mid-flight cancels
  // the loader's request, and the page would ask again.
  const history = useQuery({
    ...alertQueries.history(projectId, HISTORY),
    enabled: !!project,
    subscribed: !!project,
  });
  const update = useMutation(alertMutations.updateRule(projectId));
  const permissions = usePermissionsLater();
  const canCreate = permissions.can('alert-rules', 'create', projectId);
  const canReadMonitors = canMetricMonitors(permissions, 'read', projectId);
  const canCreateMonitors = canMetricMonitors(permissions, 'create', projectId);
  // Who cannot manage channels sees their names, and no way into settings.
  const canManageChannels = permissions.can('integrations', 'read');
  // A paused or resumed rule is an update; without it the switches stay put.
  const busy =
    update.isPending || !permissions.can('alert-rules', 'update', projectId);

  const failed = (history.data ?? []).filter(
    (h) => h.status === 'failed',
  ).length;

  const toggle = (rule: AlertRuleResponse, enabled: boolean) =>
    update.mutate(
      { ruleId: rule.id, body: { is_enabled: enabled } },
      {
        onError: (error) => toastFailure(t('ruleDialog.saveFailed'), error),
        onSuccess: () =>
          toast.success(t(enabled ? 'list.resumed' : 'list.pausedToast')),
      },
    );

  return (
    <div className="flex h-full flex-col">
      <title>{t('overview.metaTitle')}</title>
      <PageHeader
        title={t('overview.title')}
        summary={summary(t, failed, project, rules)}
        actions={
          <div className="flex items-center gap-2">
            {canManageChannels ? (
              <ChannelsButton
                href={channelsHref(projectId)}
                integrations={integrations}
              />
            ) : null}
            {view === 'monitors' ? (
              <NewMonitorButton
                projectId={projectId}
                canCreate={canCreateMonitors}
              />
            ) : null}
            <NewAlertButton projectId={projectId} canCreate={canCreate} />
          </div>
        }
        tabs={
          <Tabs
            value={view}
            onValueChange={(next) =>
              navigate({
                search: {
                  view:
                    next === 'rules'
                      ? undefined
                      : (next as 'monitors' | 'deliveries'),
                },
              })
            }
          >
            <TabList>
              <Tab value="rules">
                {t('overview.tabRules', { count: rules?.length ?? 0 })}
              </Tab>
              {canReadMonitors ? (
                <Tab value="monitors">{t('overview.tabMonitors')}</Tab>
              ) : null}
              <Tab value="deliveries">{t('overview.tabDeliveries')}</Tab>
            </TabList>
          </Tabs>
        }
      />
      <Page scroll={view === 'rules' && rules?.length === 0}>
        {integrations?.length === 0 && canManageChannels ? (
          <NoChannels href={channelsHref(projectId)} />
        ) : null}
        {view === 'monitors' ? (
          <MetricMonitorsPane
            projectId={projectId}
            canCreate={canCreateMonitors}
          />
        ) : view === 'deliveries' ? (
          <div className="flex min-h-0 flex-1 flex-col overflow-hidden rounded-lg border border-border bg-panel">
            <Deliveries projectId={projectId} rules={rules} history={history} />
          </div>
        ) : (
          <RulesPane
            projectId={projectId}
            rules={rules}
            integrations={integrations}
            canCreate={canCreate}
            metricMonitorHref={
              canCreateMonitors ? newMonitorHref(projectId) : undefined
            }
            busy={busy}
            onToggle={toggle}
          />
        )}
      </Page>
    </div>
  );
}

/**
 * The project's metric monitors: each crossing of its threshold opens an
 * issue, which the rules notify of. A row opens its form.
 */
function MetricMonitorsPane({
  projectId,
  canCreate,
}: {
  projectId: number;
  canCreate: boolean;
}) {
  const tMetrics = useTranslations('metrics');
  const monitors = useQuery(metricQueries.monitors(projectId));
  const href = (monitor: MetricMonitor) =>
    monitorEditHref(projectId, monitor.id);
  if (monitors.data?.length === 0) {
    return (
      <div className="flex flex-col gap-1 py-16 text-center">
        <Text variant="body">{tMetrics('monitors.emptyTitle')}</Text>
        {canCreate ? (
          <Text variant="meta" tone="subtle">
            {tMetrics.rich('monitors.emptyDescription', {
              link: (chunks) => (
                <Link
                  href={newMonitorHref(projectId)}
                  className="text-fg underline"
                >
                  {chunks}
                </Link>
              ),
            })}
          </Text>
        ) : null}
      </div>
    );
  }
  return (
    <QueryState
      query={monitors}
      placeholder={<MetricMonitorsTable href={href} />}
      title={tMetrics('monitors.loadFailed')}
    >
      {(rows) => <MetricMonitorsTable monitors={rows} href={href} />}
    </QueryState>
  );
}

function ChannelsButton({
  href,
  integrations,
}: {
  href: string;
  integrations?: AlertIntegration[];
}) {
  const t = useTranslations('alerts');
  return (
    <Button icon={IntegrationsIcon} render={<Link href={href} />}>
      {integrations ? (
        t('overview.channels', { count: integrations.length })
      ) : (
        <Skeleton className="h-3 w-16" />
      )}
    </Button>
  );
}

/** The rules; with none, a way to start, or a word for who cannot create any. */
function RulesPane({
  projectId,
  rules,
  integrations,
  canCreate,
  metricMonitorHref,
  busy,
  onToggle,
}: {
  projectId: number;
  rules?: AlertRuleResponse[];
  integrations?: AlertIntegration[];
  canCreate: boolean;
  /** Where a metric monitor is made, for who may make one. */
  metricMonitorHref?: string;
  busy: boolean;
  onToggle: (rule: AlertRuleResponse, enabled: boolean) => void;
}) {
  const t = useTranslations('alerts');
  if (rules?.length === 0) {
    return canCreate ? (
      <AlertStarters
        projectId={projectId}
        metricMonitorHref={metricMonitorHref}
      />
    ) : (
      <p className="py-16 text-center text-fg-subtle text-meta">
        {t('overview.noRules')}
      </p>
    );
  }
  return (
    <RulesTable
      projectId={projectId}
      rules={rules}
      integrations={integrations ?? []}
      busy={busy}
      onToggle={onToggle}
    />
  );
}

function NewAlertButton({
  projectId,
  canCreate,
}: {
  projectId: number;
  canCreate: boolean;
}) {
  const t = useTranslations('alerts');
  if (!canCreate) return null;
  return (
    <Button
      variant="primary"
      icon={NewIcon}
      render={<Link href={newAlertHref(projectId)} />}
    >
      {t('overview.new')}
    </Button>
  );
}

/** A new metric monitor, from its own tab. */
function NewMonitorButton({
  projectId,
  canCreate,
}: {
  projectId: number;
  canCreate: boolean;
}) {
  const tMetrics = useTranslations('metrics');
  if (!canCreate) return null;
  return (
    <Button icon={NewIcon} render={<Link href={newMonitorHref(projectId)} />}>
      {tMetrics('monitors.create')}
    </Button>
  );
}

/** What the alerts can be sent through is not set up yet. */
function NoChannels({ href }: { href: string }) {
  const t = useTranslations('alerts');
  return (
    <div className="flex shrink-0 flex-col gap-1 rounded-lg border border-border-brand bg-success-surface px-4 py-3">
      <Text variant="body">{t('overview.noChannelsTitle')}</Text>
      <Text variant="meta" tone="subtle">
        {t.rich('overview.noChannelsDescription', {
          link: (chunks) => (
            <Link href={href} className="text-fg underline">
              {chunks}
            </Link>
          ),
        })}
      </Text>
    </div>
  );
}

/**
 * Every delivery, each under the name of the alert that sent it. Skeleton
 * rows until both the deliveries and the rules that name them are in.
 */
function Deliveries({
  projectId,
  rules,
  history,
}: {
  projectId: number;
  rules?: AlertRuleResponse[];
  history: UseQueryResult<AlertHistory[], ApiError>;
}) {
  const t = useTranslations('alerts');
  const placeholder = (
    <div className="flex flex-col">
      {Array.from({ length: 6 }, (_, row) => (
        <div
          // Placeholder rows have no identity beyond their position.
          // react-doctor-disable-next-line react-doctor/no-array-index-as-key
          key={row}
          className="flex items-center gap-4 border-b border-border-divider px-4 py-3 last:border-b-0"
        >
          <Skeleton className="h-4 w-40" />
          <Skeleton className="h-3 flex-1" />
          <Skeleton className="h-3 w-20" />
        </div>
      ))}
    </div>
  );
  if (!rules) return placeholder;
  return (
    <QueryState
      query={history}
      placeholder={placeholder}
      title={t('overview.loadFailed')}
    >
      {(deliveries) => (
        <HistoryTable
          projectId={projectId}
          history={deliveries}
          ruleNames={new Map(rules.map((r) => [r.id, r.name]))}
          ruleHref={(ruleId) => alertHref(projectId, ruleId)}
        />
      )}
    </QueryState>
  );
}

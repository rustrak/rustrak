import {
  Button,
  confirm,
  DeleteIcon,
  EditIcon,
  FactList,
  Figure,
  FigureStrip,
  Panel,
  RailBlock,
  Skeleton,
  Switch,
} from '@rustrak/ui';
import {
  noop,
  useMutation,
  useQuery,
  useSuspenseQuery,
} from '@tanstack/react-query';
import { createFileRoute } from '@tanstack/react-router';
import { type ReactNode } from 'react';
import { toast } from 'sonner';
import { useFormatter } from 'use-intl';
import { alertMutations } from '@/features/alert/api/mutations';
import { alertQueries } from '@/features/alert/api/queries';
import {
  alertHref,
  alertsHref,
  ruleShape,
} from '@/features/alert/model/rule-summary';
import {
  HistoryChart,
  HistoryTable,
} from '@/features/alert/ui/components/alert-history';
import { AlertTypeIcon } from '@/features/alert/ui/components/alert-type-icon';
import { ProviderIcon } from '@/features/alert/ui/components/provider-icon';
import { useFrequency } from '@/features/alert/ui/components/rule-list';
import {
  RuleSentence,
  useAlertTypeName,
} from '@/features/alert/ui/components/rule-sentence';
import { useRelativeTime } from '@/shared/i18n/use-now';
import { useTranslations } from '@/shared/i18n/use-translations';
import { hasLevel } from '@/shared/lib/rule-conditions';
import {
  DetailBody,
  DetailHeader,
  DetailMain,
  DetailRail,
} from '@/shared/ui/components/detail-layout';
import { Link } from '@/shared/ui/components/link';
import { PageLoading } from '@/shared/ui/components/page-loading';
import { QueryState } from '@/shared/ui/components/query-state';
import { usePageTrail } from '@/shared/ui/hooks/use-page-trail';
import { usePermissionsLater } from '@/shared/ui/hooks/use-permissions';
import { useRouter } from '@/shared/ui/hooks/use-router';
import { useToastFailure } from '@/shared/ui/hooks/use-toast-failure';

/**
 * One alert, laid out as the endpoint and monitor pages are: what it is and
 * what can be done to it in the header, what it has sent in the reading
 * column -- per day, then delivery by delivery with the reason for every
 * failure and skip -- and how it is set up in the rail.
 */
export const Route = createFileRoute(
  '/_authenticated/projects/$id/alerts/$ruleId/',
)({
  // The rule and its channels are the page; what it has sent arrives after.
  loader: ({ context: { queryClient }, params }) => {
    const reads = ruleReads(params);
    void queryClient.query(reads.rule).catch(noop);
    void queryClient.query(alertQueries.integrations()).catch(noop);
    void queryClient.query(reads.history).catch(noop);
    void queryClient.query(reads.days).catch(noop);
  },
  pendingComponent: AlertLoading,
  component: AlertPage,
});

function ruleReads(params: { id: number; ruleId: string }) {
  const projectId = params.id;
  const ruleId = Number.parseInt(params.ruleId, 10);
  return {
    rule: alertQueries.rule(projectId, ruleId),
    history: alertQueries.history(projectId, { ruleId, limit: 100 }),
    // Counted on the server: the table below is only the newest page.
    days: alertQueries.historyByDay(projectId, { ruleId, days: 14 }),
  };
}

function AlertPage() {
  const t = useTranslations('alerts');
  const typeName = useAlertTypeName();
  const toastFailure = useToastFailure();
  const format = useFormatter();
  const relativeTime = useRelativeTime();
  const frequency = useFrequency();
  const params = Route.useParams();
  const router = useRouter();
  const projectId = params.id;
  const reads = ruleReads(params);
  const { data: rule } = useSuspenseQuery(reads.rule);
  const { data: integrations } = useSuspenseQuery(alertQueries.integrations());
  const history = useQuery(reads.history);
  const days = useQuery(reads.days);
  const update = useMutation(alertMutations.updateRule(projectId));
  const remove = useMutation(alertMutations.deleteRule(projectId, rule.id));
  const isPending = update.isPending || remove.isPending;
  const permissions = usePermissionsLater();
  const canUpdate = permissions.can('alert-rules', 'update', projectId);
  const canDelete = permissions.can('alert-rules', 'delete', projectId);
  usePageTrail([{ label: rule.name }]);

  const shape = ruleShape(rule, integrations);
  const linked = new Set(rule.integration_ids);
  const channels = integrations.filter((i) => linked.has(i.id));
  // A dash until the days arrive, never a zero that is not one.
  const count = (status: 'sent' | 'skipped' | 'failed') =>
    days.data?.reduce((sum, day) => sum + day[status], 0);
  const figure = (value: number | undefined) =>
    value === undefined ? '—' : format.number(value);

  const setEnabled = (enabled: boolean) =>
    update.mutate(
      { ruleId: rule.id, body: { is_enabled: enabled } },
      {
        onError: (error) => toastFailure(t('ruleDialog.saveFailed'), error),
        onSuccess: () =>
          toast.success(t(enabled ? 'list.resumed' : 'list.pausedToast')),
      },
    );

  const confirmDelete = async () => {
    const ok = await confirm({
      title: t('overview.deleteTitle', { name: rule.name }),
      description: t('overview.deleteDescription'),
      tone: 'danger',
      confirmLabel: t('common.delete'),
      cancelLabel: t('common.cancel'),
    });
    if (!ok) return;
    remove.mutate(undefined, {
      onError: (error) => toastFailure(t('overview.deleteFailed'), error),
      onSuccess: () => {
        toast.success(t('overview.deleted'));
        router.push(alertsHref(projectId));
      },
    });
  };

  const figures: [string, ReactNode][] = [
    [
      t('history.lastTriggered'),
      rule.last_triggered_at
        ? relativeTime(new Date(rule.last_triggered_at))
        : '—',
    ],
    [t('history.status.sent'), figure(count('sent'))],
    [t('history.status.skipped'), figure(count('skipped'))],
    [
      t('history.status.failed'),
      <span
        key="failed"
        className={count('failed') ? 'text-sev-error-fg' : undefined}
      >
        {figure(count('failed'))}
      </span>,
    ],
  ];

  const facts: [string, ReactNode][] = [
    [
      t('table.when'),
      <span key="when" className="inline-flex items-center gap-1.5">
        <AlertTypeIcon
          type={rule.alert_types[0]}
          className="size-3.5 text-fg-subtle"
        />
        {rule.alert_types.map(typeName).join(', ')}
      </span>,
    ],
    [
      t('editor.environments'),
      shape.environments.length
        ? shape.environments.join(', ')
        : t('editor.allEnvironments'),
    ],
    ...(!hasLevel(rule.alert_types)
      ? []
      : ([
          [
            t('editor.level'),
            shape.minLevel === 'any'
              ? t('editor.anyLevel')
              : t('editor.levelOrHigher', { level: shape.minLevel }),
          ],
        ] as [string, ReactNode][])),
    ...(rule.alert_types.includes('new_issue')
      ? ([[t('editor.minEvents'), format.number(shape.minEvents)]] as [
          string,
          ReactNode,
        ][])
      : []),
    [t('table.frequency'), frequency(rule.cooldown_minutes)],
    [
      t('detail.created'),
      <span
        key="created"
        title={format.dateTime(new Date(rule.created_at), 'dateTime')}
      >
        {relativeTime(new Date(rule.created_at))}
      </span>,
    ],
  ];

  return (
    <div className="flex h-full flex-col">
      <title>{t('overview.ruleMetaTitle', { name: rule.name })}</title>
      <DetailHeader>
        <div className="flex min-w-0 flex-col gap-1.5">
          <h1 className="text-fg text-page-title">{rule.name}</h1>
          <p className="max-w-3xl text-body text-fg-secondary leading-relaxed">
            <RuleSentence rule={shape} />
          </p>
        </div>
        <div className="flex shrink-0 flex-wrap items-center gap-2">
          <label className="me-2 flex items-center gap-2 text-fg-secondary text-meta">
            <Switch
              checked={rule.is_enabled}
              disabled={isPending || !canUpdate}
              onCheckedChange={setEnabled}
            />
            {t(rule.is_enabled ? 'overview.active' : 'list.paused')}
          </label>
          {canUpdate ? (
            <Button
              icon={EditIcon}
              render={<Link href={`${alertHref(projectId, rule.id)}/edit`} />}
            >
              {t('overview.edit')}
            </Button>
          ) : null}
          {canDelete ? (
            <Button
              variant="ghost"
              icon={DeleteIcon}
              disabled={isPending}
              onClick={confirmDelete}
            >
              {t('overview.delete')}
            </Button>
          ) : null}
        </div>
      </DetailHeader>

      <DetailBody>
        <DetailMain>
          <FigureStrip className="grid-cols-2 xl:grid-cols-4">
            {figures.map(([label, value]) => (
              <Figure key={label} label={label} value={value} />
            ))}
          </FigureStrip>
          <Panel title={t('history.last14')} hint={t('history.chartHint')}>
            <QueryState
              query={days}
              placeholder={<div className="h-[180px]" />}
              title={t('overview.loadFailed')}
            >
              {(loaded) => <HistoryChart days={loaded} />}
            </QueryState>
          </Panel>
          <Panel flush title={t('history.title')} hint={t('history.ruleHint')}>
            <QueryState
              query={history}
              placeholder={null}
              title={t('overview.loadFailed')}
            >
              {(deliveries) => (
                <HistoryTable projectId={projectId} history={deliveries} />
              )}
            </QueryState>
          </Panel>
        </DetailMain>
        <DetailRail>
          <RailBlock title={t('detail.setup')}>
            <FactList
              facts={facts}
              className="gap-y-2.5"
              valueClassName="text-right text-fg-secondary"
            />
          </RailBlock>
          <RailBlock title={t('table.notifies')}>
            <ul className="flex flex-col gap-2.5 text-meta">
              {channels.map((channel) => (
                <li key={channel.id} className="flex items-center gap-2">
                  <ProviderIcon
                    type={channel.provider_type}
                    className="size-3.5 shrink-0 text-fg-subtle"
                  />
                  <span className="min-w-0 flex-1 truncate text-fg-secondary">
                    {channel.name}
                  </span>
                  {channel.last_failure_at &&
                  (!channel.last_success_at ||
                    channel.last_failure_at > channel.last_success_at) ? (
                    <span
                      className="shrink-0 text-sev-error-fg"
                      title={channel.last_failure_message ?? undefined}
                    >
                      {t('detail.channelFailing')}
                    </span>
                  ) : null}
                </li>
              ))}
            </ul>
          </RailBlock>
        </DetailRail>
      </DetailBody>
    </div>
  );
}

/** The alert's layout, with the rule and what it has sent still to come. */
function AlertLoading() {
  const t = useTranslations('alerts');
  const figures = [
    t('history.lastTriggered'),
    t('history.status.sent'),
    t('history.status.skipped'),
    t('history.status.failed'),
  ];

  return (
    <PageLoading>
      <div className="flex h-full flex-col">
        <DetailHeader>
          <div className="flex flex-col gap-1.5">
            <Skeleton className="h-7 w-64 max-w-full" />
            <Skeleton className="my-1 h-4 w-96 max-w-full" />
          </div>
        </DetailHeader>

        <DetailBody>
          <DetailMain>
            <FigureStrip className="grid-cols-2 xl:grid-cols-4">
              {figures.map((label) => (
                <Figure
                  key={label}
                  label={label}
                  value={<Skeleton className="my-1 h-5 w-12" />}
                />
              ))}
            </FigureStrip>
            <Panel title={t('history.last14')} hint={t('history.chartHint')}>
              <Skeleton className="h-[180px] w-full" />
            </Panel>
            <Panel title={t('history.title')} hint={t('history.ruleHint')}>
              <div className="flex flex-col gap-3">
                <Skeleton className="h-4 w-full" />
                <Skeleton className="h-4 w-full" />
                <Skeleton className="h-4 w-2/3" />
              </div>
            </Panel>
          </DetailMain>
          <DetailRail>
            <RailBlock title={t('detail.setup')}>
              <div className="flex flex-col gap-2.5">
                <Skeleton className="h-3 w-full" />
                <Skeleton className="h-3 w-full" />
                <Skeleton className="h-3 w-2/3" />
              </div>
            </RailBlock>
            <RailBlock title={t('table.notifies')}>
              <Skeleton className="h-3 w-32" />
            </RailBlock>
          </DetailRail>
        </DetailBody>
      </div>
    </PageLoading>
  );
}

import { Panel, RailBlock, Skeleton } from '@rustrak/ui';
import { noop, useSuspenseQuery } from '@tanstack/react-query';
import { createFileRoute } from '@tanstack/react-router';
import { useDeferredValue } from 'react';
import { useFormatter } from 'use-intl';
import { newAlertHref } from '@/features/alert/model/rule-summary';
import { uptimeQueries } from '@/features/uptime/api/queries';
import { UptimeActions } from '@/features/uptime/ui/components/uptime-actions';
import {
  UptimeChecksTable,
  UptimeFacts,
} from '@/features/uptime/ui/components/uptime-checks-table';
import { UptimeStatus } from '@/features/uptime/ui/components/uptime-status';
import { useTranslations } from '@/shared/i18n/use-translations';
import { searchPage } from '@/shared/lib/search-params';
import {
  DetailBody,
  DetailHeader,
  DetailMain,
  DetailRail,
} from '@/shared/ui/components/detail-layout';
import { PageLoading } from '@/shared/ui/components/page-loading';
import { usePageTrail } from '@/shared/ui/hooks/use-page-trail';

const PER_PAGE = 25;

/** One uptime monitor: what it requests and every check it ran. */
export const Route = createFileRoute(
  '/_authenticated/projects/$id/uptime/m/$monitorId/',
)({
  validateSearch: (search: Record<string, unknown>) => ({
    page: searchPage(search.page),
  }),
  loaderDeps: ({ search }) => ({ page: search.page }),
  loader: ({ context: { queryClient }, params, deps }) => {
    const reads = uptimeReads(params, deps);
    void queryClient.query(reads.monitor).catch(noop);
    void queryClient.query(reads.checks).catch(noop);
  },
  pendingComponent: UptimeMonitorLoading,
  component: UptimeMonitorPage,
});

function uptimeReads(
  params: { id: number; monitorId: string },
  search: { page?: number },
) {
  return {
    monitor: uptimeQueries.detail(params.id, params.monitorId),
    checks: uptimeQueries.checks(params.id, params.monitorId, {
      page: search.page ?? 1,
      per_page: PER_PAGE,
    }),
  };
}

/** The next page of checks keeps the one on screen, dimmed, until it is in. */
function UptimeMonitorPage() {
  const t = useTranslations('uptime');
  const format = useFormatter();
  const params = Route.useParams();
  const live = Route.useSearch();
  const search = useDeferredValue(live);
  const navigate = Route.useNavigate();
  const reads = uptimeReads(params, search);
  const { data: monitor } = useSuspenseQuery(reads.monitor);
  const { data: checks } = useSuspenseQuery(reads.checks);
  usePageTrail([{ label: monitor.name }]);

  return (
    <div className="flex h-full flex-col">
      <title>{t('meta.detailTitle', { monitor: monitor.name })}</title>
      <DetailHeader>
        <div className="flex min-w-0 flex-col gap-1.5">
          <div className="flex min-w-0 flex-wrap items-center gap-2.5">
            <h1 className="truncate text-fg text-page-title">{monitor.name}</h1>
            <UptimeStatus monitor={monitor} />
          </div>
          <p className="flex min-w-0 flex-wrap items-center gap-x-2 text-fg-subtle text-meta">
            <span className="truncate font-mono text-mono-sm">
              {monitor.config.method} {monitor.config.url}
            </span>
            {monitor.last_checked_at ? (
              <>
                <span aria-hidden="true">·</span>
                <span>
                  {t('lastChecked', {
                    when: format.dateTime(
                      new Date(monitor.last_checked_at),
                      'dateTime',
                    ),
                  })}
                </span>
              </>
            ) : null}
          </p>
        </div>
        <UptimeActions
          projectId={params.id}
          monitor={monitor}
          newAlertHref={newAlertHref(
            params.id,
            ['new_issue', 'regression', 'resolved'],
            'uptime_domain_failure',
          )}
        />
      </DetailHeader>

      <DetailBody>
        <DetailMain>
          <Panel flush title={t('detail.checks')} hint={t('detail.checksHint')}>
            <UptimeChecksTable
              page={checks}
              currentPage={search.page ?? 1}
              pending={search !== live}
              onPageChange={(next) =>
                navigate({
                  search: (prev) => ({
                    ...prev,
                    page: next === 1 ? undefined : next,
                  }),
                })
              }
            />
          </Panel>
        </DetailMain>
        <DetailRail>
          <RailBlock title={t('detail.config')}>
            <UptimeFacts monitor={monitor} />
          </RailBlock>
        </DetailRail>
      </DetailBody>
    </div>
  );
}

function UptimeMonitorLoading() {
  const t = useTranslations('uptime');
  return (
    <PageLoading>
      <div className="flex h-full flex-col">
        <DetailHeader>
          <div className="flex flex-col gap-1.5">
            <Skeleton className="h-7 w-56 max-w-full" />
            <Skeleton className="my-0.5 h-3.5 w-72 max-w-full" />
          </div>
        </DetailHeader>
        <DetailBody>
          <DetailMain>
            <Panel title={t('detail.checks')} hint={t('detail.checksHint')}>
              <div className="flex flex-col gap-2.5">
                <Skeleton className="h-3 w-full" />
                <Skeleton className="h-3 w-full" />
                <Skeleton className="h-3 w-2/3" />
              </div>
            </Panel>
          </DetailMain>
          <DetailRail>
            <RailBlock title={t('detail.config')}>
              <Skeleton className="h-3 w-full" />
            </RailBlock>
          </DetailRail>
        </DetailBody>
      </div>
    </PageLoading>
  );
}

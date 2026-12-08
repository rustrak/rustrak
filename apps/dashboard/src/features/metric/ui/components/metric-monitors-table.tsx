import type { MetricMonitor } from '@rustrak/client';
import { cn, focusRingInset, Skeleton } from '@rustrak/ui';
import { useFormatter } from 'use-intl';
import { useRelativeTime } from '@/shared/i18n/use-now';
import { useTranslations } from '@/shared/i18n/use-translations';
import { Link } from '@/shared/ui/components/link';

const COLUMNS =
  'lg:grid-cols-[minmax(0,1.3fr)_minmax(0,1.3fr)_minmax(0,1fr)_minmax(0,1fr)_7rem_8rem]';

/**
 * Every metric monitor of the project, a row each, in the alerts' table
 * shape: its name and whether it is over its threshold now, what it reads,
 * the rule, what narrows it, the last value read and when. A row opens its
 * form.
 */
export function MetricMonitorsTable({
  monitors,
  href,
}: {
  /** Absent while they load: the table draws skeleton rows. */
  monitors?: MetricMonitor[];
  href: (monitor: MetricMonitor) => string;
}) {
  const t = useTranslations('metrics');
  const format = useFormatter();
  const relativeTime = useRelativeTime();

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden rounded-lg border border-border bg-panel">
      <div
        className={cn(
          'hidden shrink-0 gap-4 border-border-divider border-b px-4 py-2.5 text-column text-fg-meta lg:grid',
          COLUMNS,
        )}
      >
        <span>{t('monitors.table.monitor')}</span>
        <span>{t('monitors.table.reads')}</span>
        <span>{t('monitors.table.rule')}</span>
        <span>{t('monitors.table.filters')}</span>
        <span className="text-right">{t('monitors.table.lastValue')}</span>
        <span className="text-right">{t('monitors.table.lastRun')}</span>
      </div>
      <ul className="min-h-0 flex-1 divide-y divide-border-divider overflow-y-auto">
        {monitors ? null : <RowsSkeleton />}
        {monitors?.map((monitor) => {
          const triggered = monitor.status === 'triggered';
          return (
            <li key={monitor.id}>
              <Link
                href={href(monitor)}
                className={cn(
                  'grid w-full grid-cols-1 gap-x-4 gap-y-1.5 px-4 py-3 text-left transition-colors hover:bg-surface-hover lg:items-center',
                  COLUMNS,
                  focusRingInset,
                )}
              >
                <span className="flex min-w-0 items-center gap-3">
                  <span
                    aria-hidden="true"
                    className={cn(
                      'h-8 w-0.75 shrink-0 rounded-pill',
                      triggered ? 'bg-danger' : 'bg-success',
                    )}
                  />
                  <span className="flex min-w-0 flex-col">
                    <span className="truncate font-medium text-body text-fg">
                      {monitor.name}
                    </span>
                    <span
                      className={cn(
                        'text-meta',
                        triggered ? 'text-danger-fg' : 'text-fg-subtle',
                      )}
                    >
                      {t(`monitors.status.${monitor.status}`)}
                    </span>
                  </span>
                </span>
                <span className="truncate font-mono text-fg-secondary text-meta">
                  {t('chartOf', {
                    aggregate: t(`aggregates.${monitor.aggregate}`),
                    name: monitor.metric_name,
                  })}
                </span>
                <span className="truncate text-fg-secondary text-meta">
                  {t('monitors.rule', {
                    comparison: t(`monitors.comparison.${monitor.comparison}`),
                    threshold: format.number(monitor.threshold),
                    window: t('monitors.window', {
                      minutes: monitor.window_minutes,
                    }),
                  })}
                </span>
                <span className="truncate font-mono text-fg-subtle text-meta">
                  {[monitor.query, monitor.environment]
                    .filter(Boolean)
                    .join(' · ') || t('monitors.table.noFilters')}
                </span>
                <span className="text-fg-secondary text-meta tabular-nums lg:text-right">
                  {monitor.last_value === null
                    ? '–'
                    : format.number(monitor.last_value)}
                </span>
                <span className="text-fg-subtle text-meta tabular-nums lg:text-right">
                  {monitor.last_evaluated_at
                    ? relativeTime(new Date(monitor.last_evaluated_at))
                    : t('monitors.table.notYet')}
                </span>
              </Link>
            </li>
          );
        })}
      </ul>
    </div>
  );
}

/** Rows in the table's columns, at the size of what replaces them. */
function RowsSkeleton() {
  return Array.from({ length: 4 }, (_, row) => (
    <li
      // Placeholder rows have no identity beyond their position.
      // react-doctor-disable-next-line react-doctor/no-array-index-as-key
      key={row}
      className={cn(
        'grid grid-cols-1 gap-x-4 gap-y-1.5 px-4 py-3 lg:items-center',
        COLUMNS,
      )}
    >
      <span className="flex items-center gap-3">
        <Skeleton className="h-8 w-0.75" />
        <Skeleton className="h-4 w-40" />
      </span>
      <Skeleton className="h-3 w-40" />
      <Skeleton className="h-3 w-32" />
      <Skeleton className="h-3 w-24" />
      <Skeleton className="h-3 w-12 lg:ms-auto" />
      <Skeleton className="h-3 w-16 lg:ms-auto" />
    </li>
  ));
}

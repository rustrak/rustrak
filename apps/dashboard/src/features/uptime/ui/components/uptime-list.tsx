import type { UptimeMonitorResponse } from '@rustrak/client';
import { cn, Skeleton } from '@rustrak/ui';
import { useFormatter } from 'use-intl';
import { uptimeHref } from '@/features/uptime/lib/href';
import { useTranslations } from '@/shared/i18n/use-translations';
import { Link } from '@/shared/ui/components/link';
import { UptimeStatus } from './uptime-status';

const cell = 'px-5 py-2.5 whitespace-nowrap';

/** Every monitor of the project: what it requests, how often, and how it is. */
export function UptimeList({
  projectId,
  monitors,
}: {
  projectId: number;
  /** Absent while loading. */
  monitors?: UptimeMonitorResponse[];
}) {
  const t = useTranslations('uptime');
  const format = useFormatter();
  return (
    <div className="overflow-x-auto rounded-xl border border-border bg-surface">
      <table className="w-full text-body">
        <thead>
          <tr className="border-border-divider border-b text-left text-column text-fg-meta">
            <th className={cn(cell, 'font-normal')}>{t('columns.monitor')}</th>
            <th className={cn(cell, 'font-normal')}>{t('columns.status')}</th>
            <th className={cn(cell, 'hidden font-normal md:table-cell')}>
              {t('columns.interval')}
            </th>
            <th className={cn(cell, 'hidden font-normal md:table-cell')}>
              {t('columns.lastCheck')}
            </th>
          </tr>
        </thead>
        <tbody className="divide-y divide-border-divider">
          {monitors
            ? monitors.map((monitor) => (
                <tr key={monitor.id}>
                  <td className={cn(cell, 'max-w-0 w-full')}>
                    <Link
                      href={uptimeHref(projectId, monitor.id)}
                      className="block truncate text-fg hover:underline"
                    >
                      {monitor.name}
                    </Link>
                    <span className="block truncate font-mono text-fg-subtle text-mono-sm">
                      {monitor.config.method} {monitor.config.url}
                    </span>
                  </td>
                  <td className={cell}>
                    <UptimeStatus monitor={monitor} />
                  </td>
                  <td
                    className={cn(
                      cell,
                      'hidden text-fg-secondary md:table-cell',
                    )}
                  >
                    {t(`intervals.${monitor.config.interval_seconds}`)}
                  </td>
                  <td
                    className={cn(
                      cell,
                      'hidden text-fg-subtle tabular-nums md:table-cell',
                    )}
                  >
                    {monitor.last_checked_at
                      ? format.dateTime(
                          new Date(monitor.last_checked_at),
                          'dateTime',
                        )
                      : t('never')}
                  </td>
                </tr>
              ))
            : [0, 1, 2].map((row) => (
                <tr key={row}>
                  <td className={cell} colSpan={4}>
                    <Skeleton className="h-8 w-full" />
                  </td>
                </tr>
              ))}
        </tbody>
      </table>
    </div>
  );
}

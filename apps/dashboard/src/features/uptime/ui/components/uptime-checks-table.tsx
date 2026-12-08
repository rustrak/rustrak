import type {
  UptimeListChecksResponse,
  UptimeMonitorResponse,
} from '@rustrak/client';
import {
  Button,
  ChevronLeftIcon,
  ChevronRightIcon,
  cn,
  Text,
} from '@rustrak/ui';
import { useFormatter } from 'use-intl';
import { useTranslations } from '@/shared/i18n/use-translations';

const cell = 'px-5 py-2 whitespace-nowrap';

/** One monitor's checks, newest first, a page at a time. */
export function UptimeChecksTable({
  page,
  currentPage,
  pending,
  onPageChange,
}: {
  page: UptimeListChecksResponse;
  currentPage: number;
  pending: boolean;
  onPageChange: (page: number) => void;
}) {
  const t = useTranslations('uptime');
  const format = useFormatter();

  // Past the last page too, or nothing would lead back: a page that
  // cleanup emptied keeps its way to page 1.
  const pager =
    page.total_pages > 1 || currentPage > 1 ? (
      <div className="flex items-center justify-between gap-2 border-border-divider border-t px-5 pt-3">
        <Text variant="meta" tone="subtle">
          {t('pageOf', { page: currentPage, total: page.total_pages })}
        </Text>
        <div className="flex gap-1">
          <Button
            size="sm"
            variant="ghost"
            icon={ChevronLeftIcon}
            aria-label={t('newer')}
            disabled={pending || currentPage <= 1}
            onClick={() => onPageChange(currentPage - 1)}
          />
          <Button
            size="sm"
            variant="ghost"
            icon={ChevronRightIcon}
            aria-label={t('older')}
            disabled={pending || currentPage >= page.total_pages}
            onClick={() => onPageChange(currentPage + 1)}
          />
        </div>
      </div>
    ) : null;

  if (page.total_count === 0) {
    return (
      <div className="flex flex-col">
        <Text variant="meta" tone="subtle" className="px-5 py-6">
          {t('detail.noChecks')}
        </Text>
        {pager}
      </div>
    );
  }

  return (
    <div className={cn('flex flex-col', pending && 'opacity-60')}>
      <div className="overflow-x-auto">
        <table className="w-full text-body">
          <thead>
            <tr className="border-border-divider border-y text-left text-column text-fg-meta">
              <th className={cn(cell, 'font-normal')}>
                {t('checkColumns.status')}
              </th>
              <th className={cn(cell, 'font-normal')}>
                {t('checkColumns.time')}
              </th>
              <th className={cn(cell, 'text-right font-normal')}>
                {t('checkColumns.code')}
              </th>
              <th className={cn(cell, 'text-right font-normal')}>
                {t('checkColumns.duration')}
              </th>
              <th className={cn(cell, 'hidden font-normal md:table-cell')}>
                {t('checkColumns.reason')}
              </th>
            </tr>
          </thead>
          <tbody className="divide-y divide-border-divider">
            {page.items.map((check) => (
              <tr key={check.id}>
                <td
                  className={cn(
                    cell,
                    check.status === 'failure'
                      ? 'text-sev-error-fg'
                      : 'text-fg',
                  )}
                >
                  {t(
                    check.status === 'failure'
                      ? 'checkStatus.failure'
                      : 'checkStatus.success',
                  )}
                  {/* The reason column steps aside on a phone; it shows here. */}
                  {check.status_reason ? (
                    <span className="block max-w-48 truncate text-fg-subtle text-hint md:hidden">
                      {check.status_reason}
                    </span>
                  ) : null}
                </td>
                <td className={cn(cell, 'text-fg-secondary tabular-nums')}>
                  {format.dateTime(new Date(check.created_at), 'precise')}
                </td>
                <td
                  className={cn(
                    cell,
                    'text-right font-mono text-fg-secondary text-mono-sm tabular-nums',
                  )}
                >
                  {check.http_status_code ?? '-'}
                </td>
                <td
                  className={cn(
                    cell,
                    'text-right font-mono text-fg-secondary text-mono-sm tabular-nums',
                  )}
                >
                  {check.duration_ms == null
                    ? '-'
                    : t('ms', { ms: check.duration_ms })}
                </td>
                <td
                  className={cn(
                    cell,
                    'hidden max-w-md truncate text-fg-subtle md:table-cell',
                  )}
                  title={check.status_reason ?? undefined}
                >
                  {check.status_reason ?? ''}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      {pager}
    </div>
  );
}

/** The monitor's configuration, for the rail. */
export function UptimeFacts({ monitor }: { monitor: UptimeMonitorResponse }) {
  const t = useTranslations('uptime');
  const { config } = monitor;
  const facts: [string, string][] = [
    [t('form.method'), config.method],
    [t('form.interval'), t(`intervals.${config.interval_seconds}`)],
    [t('form.timeout'), t('ms', { ms: config.timeout_ms })],
    [t('form.environment'), monitor.environment],
    [
      t('form.downtimeThreshold'),
      t('checksCount', { count: config.downtime_threshold }),
    ],
    [
      t('form.recoveryThreshold'),
      t('checksCount', { count: config.recovery_threshold }),
    ],
    [t('form.headers'), String(config.headers.length)],
    [t('form.traceSampling'), t(config.trace_sampling ? 'yes' : 'no')],
    [t('form.assertion'), t(config.assertion ? 'yes' : 'no')],
  ];
  return (
    <dl className="flex flex-col gap-2 text-meta">
      {facts.map(([label, value]) => (
        <div key={label} className="flex items-center justify-between gap-3">
          <dt className="text-fg-subtle">{label}</dt>
          <dd className="text-fg-secondary">{value}</dd>
        </div>
      ))}
    </dl>
  );
}

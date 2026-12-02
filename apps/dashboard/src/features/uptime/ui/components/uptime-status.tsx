import type { UptimeMonitorResponse } from '@rustrak/client';
import { Tag } from '@rustrak/ui';
import { useTranslations } from '@/shared/i18n/use-translations';

/** Up or down, and whether its checks are paused. */
export function UptimeStatus({ monitor }: { monitor: UptimeMonitorResponse }) {
  const t = useTranslations('uptime');
  if (monitor.status === 'disabled') {
    return (
      <Tag variant="soft" tone="neutral">
        {t('status.disabled')}
      </Tag>
    );
  }
  if (monitor.last_checked_at === null) {
    return (
      <Tag variant="soft" tone="neutral">
        {t('status.pending')}
      </Tag>
    );
  }
  return monitor.uptime_status === 'failed' ? (
    <Tag variant="soft" tone="error">
      {t('status.down')}
    </Tag>
  ) : (
    <Tag variant="soft" tone="brand">
      {t('status.up')}
    </Tag>
  );
}

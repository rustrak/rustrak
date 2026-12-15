import { Button, NotificationIcon } from '@rustrak/ui';
import { useTranslations } from '@/shared/i18n/use-translations';
import { Link } from '@/shared/ui/components/link';
import { usePermissionsLater } from '@/shared/ui/hooks/use-permissions';

/** To a new alert already set to outages, for who may create one. */
export function NewUptimeAlert({
  projectId,
  href,
}: {
  projectId: number;
  href: string;
}) {
  const t = useTranslations('uptime');
  if (!usePermissionsLater().can('alert-rules', 'create', projectId)) {
    return null;
  }
  return (
    <Button icon={NotificationIcon} render={<Link href={href} />}>
      {t('newAlert')}
    </Button>
  );
}

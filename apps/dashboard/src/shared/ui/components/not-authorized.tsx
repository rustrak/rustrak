import { SecurityIcon, SettingsEmpty } from '@rustrak/ui';
import { useTranslations } from '@/shared/i18n/use-translations';

/**
 * Where a page's content would be, for a reader whose roles do not reach it:
 * said plainly, instead of a load that can only fail.
 */
export function NotAuthorized({
  scope = 'project',
}: {
  scope?: 'project' | 'workspace';
}) {
  const t = useTranslations('settings');
  return (
    <div className="overflow-hidden rounded-2xl border border-border-subtle bg-surface">
      <SettingsEmpty
        icon={<SecurityIcon size="2xl" />}
        title={t('notAuthorized')}
        description={
          scope === 'project'
            ? t('projectNotAuthorizedDescription')
            : t('workspaceNotAuthorizedDescription')
        }
      />
    </div>
  );
}

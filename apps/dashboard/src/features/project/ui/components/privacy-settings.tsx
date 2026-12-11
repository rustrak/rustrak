import type { ProjectResponse } from '@rustrak/client';
import { SettingRow, SettingSection, Switch } from '@rustrak/ui';
import { useMutation } from '@tanstack/react-query';
import { useId, useState } from 'react';
import { toast } from 'sonner';
import { projectMutations } from '@/features/project/api/mutations';
import { useTranslations } from '@/shared/i18n/use-translations';
import { useToastFailure } from '@/shared/ui/hooks/use-toast-failure';

/**
 * Sentry's "Prevent Storing of IP Addresses": the project stores neither the
 * address an event came from nor the IP fields its SDK sends. Saved on
 * switching, like every other switch in settings.
 */
export function PrivacySettings({
  project,
  readOnly = false,
}: {
  project: ProjectResponse;
  /** Without `project:update`: shown, not changeable. */
  readOnly?: boolean;
}) {
  const t = useTranslations('projects.privacy');
  const toastFailure = useToastFailure();
  const id = useId();
  const update = useMutation(projectMutations.update(project.id));
  // The project is the truth; only a choice still saving is held here.
  const [pending, setPending] = useState<boolean | null>(null);

  const toggle = (next: boolean) => {
    setPending(next);
    update.mutate(
      { scrub_ip_addresses: next },
      {
        onSuccess: () => toast.success(next ? t('enabled') : t('disabled')),
        onError: (error) => toastFailure(t('saveFailed'), error),
        onSettled: () => setPending(null),
      },
    );
  };

  return (
    <SettingSection title={t('title')}>
      <SettingRow
        title={t('label')}
        description={t('description')}
        htmlFor={id}
      >
        <div className="flex justify-end">
          <Switch
            id={id}
            checked={pending ?? project.scrub_ip_addresses}
            disabled={readOnly || update.isPending}
            onCheckedChange={toggle}
          />
        </div>
      </SettingRow>
    </SettingSection>
  );
}

import type { ProjectResponse } from '@rustrak/client';
import { SettingRow, SettingSection, Switch } from '@rustrak/ui';
import { useSelector } from '@tanstack/react-form';
import { useMutation } from '@tanstack/react-query';
import { useId, useState } from 'react';
import { toast } from 'sonner';
import { projectMutations } from '@/features/project/api/mutations';
import { useTranslations } from '@/shared/i18n/use-translations';
import {
  applyServerFieldErrors,
  setServerErrors,
} from '@/shared/lib/form-errors';
import { useAppForm } from '@/shared/ui/components/app-form';
import { SavableRow } from './general-settings-form/savable-row';

/**
 * A Sentry DSN that also gets every event this project receives, so someone
 * trying Rustrak keeps their Sentry. The switch pauses it and keeps the DSN;
 * empty removes it. The server says when the value is not a DSN.
 */
export function ForwardSettings({
  project,
  readOnly,
}: {
  project: ProjectResponse;
  /** Without `project:update`: shown, not changeable. */
  readOnly: boolean;
}) {
  const t = useTranslations('projects.forward');
  const formT = useTranslations();
  const switchId = useId();
  const update = useMutation(projectMutations.update(project.id));
  const stored = project.forward_dsn ?? '';
  const form = useAppForm({ defaultValues: { forward_dsn: stored } });
  const value = useSelector(form.store, (state) => state.values.forward_dsn);
  // Only a choice still saving is held here; the project is the truth.
  const [pendingEnabled, setPendingEnabled] = useState<boolean | null>(null);
  const enabled = pendingEnabled ?? project.forward_enabled;

  const toggle = (next: boolean) => {
    setPendingEnabled(next);
    update.mutate(
      { forward_enabled: next },
      {
        onSuccess: () => toast.success(next ? t('enabled') : t('disabled')),
        onError: (error) =>
          toast.error(t('saveFailed'), { description: error.error.message }),
        onSettled: () => setPendingEnabled(null),
      },
    );
  };

  // The server's "not a DSN" stays under the input until the value changes:
  // nothing else re-validates a row that saves on its own.
  const clearServerError = () => setServerErrors(form, {});

  const save = () => {
    const next = form.getFieldValue('forward_dsn').trim();
    update.mutate(
      { forward_dsn: next || null },
      {
        onSuccess: () => {
          form.setFieldValue('forward_dsn', next);
          if (!next) toast.success(t('removed'));
          else toast.success(enabled ? t('saved') : t('savedPaused'));
        },
        onError: (error) => {
          const applied = applyServerFieldErrors(form, error.error, {
            labels: { forward_dsn: t('label') },
            t: formT,
          });
          if (applied.formLevel) {
            toast.error(t('saveFailed'), { description: applied.formLevel });
          }
        },
      },
    );
  };

  return (
    <form.AppForm>
      <SettingSection title={t('title')}>
        <SettingRow
          title={t('switch')}
          description={t('switchDescription')}
          htmlFor={switchId}
        >
          <div className="flex justify-end">
            <Switch
              id={switchId}
              checked={stored !== '' && enabled}
              disabled={stored === '' || readOnly || update.isPending}
              onCheckedChange={toggle}
            />
          </div>
        </SettingRow>
        <form.AppField name="forward_dsn">
          {() => (
            <SavableRow
              title={t('label')}
              description={t('description')}
              placeholder="https://<key>@o0.ingest.sentry.io/<project>"
              className="font-mono"
              isPending={update.isPending}
              readOnly={readOnly}
              hasChanges={value.trim() !== stored}
              onSave={save}
              onEdit={clearServerError}
            />
          )}
        </form.AppField>
      </SettingSection>
    </form.AppForm>
  );
}

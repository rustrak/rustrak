import type { ProjectResponse, UpdateProject } from '@rustrak/client';
import { SettingRow, SettingSection, Switch } from '@rustrak/ui';
import { useSelector } from '@tanstack/react-form';
import { useMutation } from '@tanstack/react-query';
import { useId, useState } from 'react';
import { toast } from 'sonner';
import { projectMutations } from '@/features/project/api/mutations';
import { useTranslations } from '@/shared/i18n/use-translations';
import { useAppForm } from '@/shared/ui/components/app-form';
import { useToastFailure } from '@/shared/ui/hooks/use-toast-failure';
import { SavableRow } from './general-settings-form/savable-row';

type Toggle = 'scrub_data' | 'scrub_defaults' | 'scrub_ip_addresses';
type Fields = 'sensitive_fields' | 'safe_fields';

/** `pin, plan` as the server's list, blanks dropped. */
const toList = (text: string) =>
  text
    .split(',')
    .map((field) => field.trim())
    .filter(Boolean);

/**
 * Sentry's Security & Privacy settings: the data scrubber with its defaults
 * and fields, and "Prevent Storing of IP Addresses". Switches save on
 * switching; a field list saves on leaving it, like every other field in
 * settings.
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
  const update = useMutation(projectMutations.update(project.id));
  // The project is the truth; only a choice still saving is held here.
  const [pending, setPending] = useState<Partial<Record<Toggle, boolean>>>({});
  const stored = {
    sensitive_fields: project.sensitive_fields.join(', '),
    safe_fields: project.safe_fields.join(', '),
  };
  const form = useAppForm({ defaultValues: stored });
  const values = useSelector(form.store, (state) => state.values);

  const save = (changes: UpdateProject, done: string, after?: () => void) =>
    update.mutate(changes, {
      onSuccess: () => {
        after?.();
        toast.success(done);
      },
      onError: (error) => toastFailure(t('saveFailed'), error),
    });

  const toggle = (key: Toggle) => (next: boolean) => {
    setPending((held) => ({ ...held, [key]: next }));
    update.mutate(
      { [key]: next },
      {
        onSuccess: () =>
          toast.success(t(next ? `${key}.enabled` : `${key}.disabled`)),
        onError: (error) => toastFailure(t('saveFailed'), error),
        onSettled: () => setPending(({ [key]: _, ...rest }) => rest),
      },
    );
  };

  const saveFields = (key: Fields) => () => {
    const list = toList(form.getFieldValue(key));
    save({ [key]: list }, t(`${key}.saved`), () =>
      form.setFieldValue(key, list.join(', ')),
    );
  };

  const scrubbing = pending.scrub_data ?? project.scrub_data;

  return (
    <form.AppForm>
      <SettingSection title={t('title')}>
        {(['scrub_data', 'scrub_defaults'] as const).map((key) => (
          <ToggleRow
            key={key}
            title={t(`${key}.label`)}
            description={t(`${key}.description`)}
            checked={pending[key] ?? project[key]}
            disabled={
              readOnly ||
              update.isPending ||
              (key === 'scrub_defaults' && !scrubbing)
            }
            onChange={toggle(key)}
          />
        ))}
        {(['sensitive_fields', 'safe_fields'] as const).map((key) => (
          <form.AppField key={key} name={key}>
            {() => (
              <SavableRow
                title={t(`${key}.label`)}
                description={t(`${key}.description`)}
                placeholder={t(`${key}.placeholder`)}
                className="font-mono"
                isPending={update.isPending}
                readOnly={
                  readOnly || (key === 'sensitive_fields' && !scrubbing)
                }
                hasChanges={toList(values[key]).join(', ') !== stored[key]}
                onSave={saveFields(key)}
                onEdit={() => {}}
              />
            )}
          </form.AppField>
        ))}
        <ToggleRow
          title={t('scrub_ip_addresses.label')}
          description={t('scrub_ip_addresses.description')}
          checked={pending.scrub_ip_addresses ?? project.scrub_ip_addresses}
          disabled={readOnly || update.isPending}
          onChange={toggle('scrub_ip_addresses')}
        />
      </SettingSection>
    </form.AppForm>
  );
}

function ToggleRow({
  title,
  description,
  checked,
  disabled,
  onChange,
}: {
  title: string;
  description: string;
  checked: boolean;
  disabled: boolean;
  onChange: (next: boolean) => void;
}) {
  const id = useId();
  return (
    <SettingRow title={title} description={description} htmlFor={id}>
      <div className="flex justify-end">
        <Switch
          id={id}
          checked={checked}
          disabled={disabled}
          onCheckedChange={onChange}
        />
      </div>
    </SettingRow>
  );
}

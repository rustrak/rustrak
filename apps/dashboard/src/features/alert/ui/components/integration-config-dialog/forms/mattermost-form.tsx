import { SettingSection } from '@rustrak/ui';
import { useMemo } from 'react';
import { useTranslations } from 'use-intl';
import {
  MATTERMOST_FIELD_MAP,
  type MattermostFormData,
  mattermostDefaults,
  mattermostFormSchema,
} from '@/features/alert/model/integration-forms';
import { useIntegrationSubmit } from '@/features/alert/ui/hooks/use-integration-submit';
import { revalidateLogic, useAppForm } from '@/shared/ui/components/app-form';
import { ConfigFooter } from '../fields/config-footer';
import { EnabledField } from '../fields/enabled-field';
import { DeleteSection, TestRow } from '../fields/form-chrome';
import { NameField } from '../fields/name-field';
import { TextInputField } from '../fields/text-input-field';
import type { ConfigFormProps } from '../provider-form';

export function MattermostForm({
  onOpenChange,
  existingIntegration,
  onTest,
  onDelete,
  isPending: parentPending,
}: ConfigFormProps) {
  const t = useTranslations('alerts');

  const globalT = useTranslations();

  const schema = useMemo(() => mattermostFormSchema(t), [t]);
  const form = useAppForm({
    defaultValues: mattermostDefaults(existingIntegration),
    validationLogic: revalidateLogic(),
    validators: { onDynamic: schema },
    onSubmit: ({ value }) => submit(value),
  });

  const { submit, isPending } = useIntegrationSubmit<MattermostFormData>({
    form,
    existingIntegration,
    providerType: 'mattermost',
    credentials: (data) => ({
      method: 'webhook',
      webhook_url: data.webhook_url,
    }),
    fieldMap: MATTERMOST_FIELD_MAP,
    labels: {
      name: t('common.fieldName'),
      webhook_url: t('mattermost.fieldWebhookUrl'),
    },
    messages: {
      saveFailed: t('mattermost.saveFailed'),
      created: t('mattermost.created'),
      updated: t('mattermost.updated'),
    },
    t: globalT,
    onSaved: () => onOpenChange(false),
  });

  const isLoading = isPending || parentPending;

  return (
    <form.AppForm>
      <form.Form>
        <SettingSection title={t('page.general')}>
          <form.AppField name="name">
            {() => (
              <NameField
                placeholder={t('mattermost.namePlaceholder')}
                disabled={isLoading}
              />
            )}
          </form.AppField>
          <form.AppField name="is_enabled">
            {() => <EnabledField disabled={isLoading} />}
          </form.AppField>
        </SettingSection>

        <SettingSection
          title={t('page.connection')}
          description={t('mattermost.description')}
        >
          <form.AppField key="webhook_url" name="webhook_url">
            {() => (
              <TextInputField
                label={t('mattermost.webhookUrlLabel')}
                placeholder={t('mattermost.webhookUrlPlaceholder')}
                description={t('mattermost.webhookUrlDescription')}
                type="url"
                disabled={isLoading}
              />
            )}
          </form.AppField>
          {existingIntegration ? (
            <TestRow
              hint={t('mattermost.testWebhookHint')}
              disabled={isLoading}
              onTest={() => onTest(existingIntegration)}
            />
          ) : null}
        </SettingSection>

        {existingIntegration ? (
          <DeleteSection
            integration={existingIntegration}
            disabled={isLoading}
            onDelete={onDelete}
          />
        ) : null}

        <ConfigFooter
          submitLabel={
            existingIntegration
              ? t('common.saveChanges')
              : t('mattermost.addIntegration')
          }
          isLoading={isLoading}
          onCancel={() => onOpenChange(false)}
          error={<form.RootError />}
        />
      </form.Form>
    </form.AppForm>
  );
}

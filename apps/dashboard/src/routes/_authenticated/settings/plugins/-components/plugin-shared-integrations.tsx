import type { PluginSummary } from '@rustrak/client';
import { SettingRow, SettingSection, SettingsEmpty, Switch } from '@rustrak/ui';
import { useMutation, useQuery } from '@tanstack/react-query';
import { alertQueries } from '@/features/alert/api/queries';
import { pluginMutations } from '@/features/plugin/api/mutations';
import { useIntegrationLabel } from '@/features/plugin/ui/components/plugin-asks';
import { useTranslations } from '@/shared/i18n/use-translations';
import { useToastFailure } from '@/shared/ui/hooks/use-toast-failure';

/**
 * For a plugin that sends directly: which of the instance's integrations of
 * the kinds it declares it may send through, wherever it says. The owner's
 * choice, one switch each.
 */
export function PluginSharedIntegrations({
  plugin,
  canManage,
}: {
  plugin: PluginSummary;
  canManage: boolean;
}) {
  const t = useTranslations('settings');
  const kindLabel = useIntegrationLabel();
  const toastFailure = useToastFailure();
  const share = useMutation(pluginMutations.shareIntegration(plugin.id));
  const direct = plugin.directIntegrations as string[];
  const all = useQuery({
    ...alertQueries.integrations(),
    enabled: direct.length > 0,
  });
  if (!direct.length || !all.data) return null;
  const integrations = all.data.filter((i) => direct.includes(i.provider_type));
  return (
    <SettingSection
      title={t('plugins.direct.title')}
      description={t('plugins.direct.hint')}
    >
      {integrations.length === 0 ? (
        <SettingsEmpty title={t('plugins.direct.none')} />
      ) : (
        integrations.map((i) => (
          <SettingRow
            key={i.id}
            title={i.name}
            description={kindLabel(i.provider_type)}
            htmlFor={`share-${i.id}`}
          >
            <div className="flex justify-end">
              <Switch
                id={`share-${i.id}`}
                checked={plugin.sharedIntegrations.includes(i.id)}
                disabled={!canManage || share.isPending}
                onCheckedChange={(shared) =>
                  share.mutate(
                    { id: i.id, shared },
                    {
                      onError: (e) =>
                        toastFailure(t('plugins.direct.failed'), e),
                    },
                  )
                }
              />
            </div>
          </SettingRow>
        ))
      )}
    </SettingSection>
  );
}

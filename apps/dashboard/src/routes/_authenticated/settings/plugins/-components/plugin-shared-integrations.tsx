import type { PluginSummary } from '@rustrak/client';
import {
  SettingRow,
  SettingSection,
  SettingsEmpty,
  SettingsListSkeleton,
  Switch,
} from '@rustrak/ui';
import { useMutation, useQuery } from '@tanstack/react-query';
import { alertQueries } from '@/features/alert/api/queries';
import { pluginMutations } from '@/features/plugin/api/mutations';
import { useIntegrationLabel } from '@/features/plugin/ui/components/plugin-asks';
import { useTranslations } from '@/shared/i18n/use-translations';
import { QueryState } from '@/shared/ui/components/query-state';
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
  const direct = new Set<string>(plugin.directIntegrations);
  const shared = new Set(plugin.sharedIntegrations);
  const all = useQuery({
    ...alertQueries.integrations(),
    enabled: direct.size > 0,
  });
  if (!direct.size) return null;
  return (
    <SettingSection
      title={t('plugins.direct.title')}
      description={t('plugins.direct.hint')}
    >
      <QueryState
        query={all}
        placeholder={<SettingsListSkeleton rows={1} />}
        title={t('integrations.loadFailed')}
      >
        {(loaded) => {
          const integrations = loaded.filter((i) =>
            direct.has(i.provider_type),
          );
          if (integrations.length === 0) {
            return <SettingsEmpty title={t('plugins.direct.none')} />;
          }
          return integrations.map((i) => (
            <SettingRow
              key={i.id}
              title={i.name}
              description={kindLabel(i.provider_type)}
              htmlFor={`share-${i.id}`}
            >
              <div className="flex justify-end">
                <Switch
                  id={`share-${i.id}`}
                  checked={shared.has(i.id)}
                  disabled={!canManage || share.isPending}
                  onCheckedChange={(next) =>
                    share.mutate(
                      { id: i.id, shared: next },
                      {
                        onError: (e) =>
                          toastFailure(t('plugins.direct.failed'), e),
                      },
                    )
                  }
                />
              </div>
            </SettingRow>
          ));
        }}
      </QueryState>
    </SettingSection>
  );
}

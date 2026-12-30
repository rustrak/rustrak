import { useTranslations } from '@/shared/i18n/use-translations';
import type { Ask } from '../../model/plugins';

const CORE_LABELS: Record<string, string> = {
  'issues:read': 'plugins.core.issuesRead',
  'issues:update': 'plugins.core.issuesUpdate',
};

const INTEGRATION_LABELS: Record<string, string> = {
  slack: 'plugins.integrations.slack',
  email: 'plugins.integrations.email',
  webhook: 'plugins.integrations.webhook',
  custom_webhook: 'plugins.integrations.customWebhook',
  github: 'plugins.integrations.github',
  gitlab: 'plugins.integrations.gitlab',
};

/** A kind of integration a plugin sends through, in words; its key when this build does not know it. */
export function useIntegrationLabel(): (kind: string) => string {
  const t = useTranslations('settings');
  return (kind) => {
    const key = INTEGRATION_LABELS[kind];
    return key ? t(key) : kind;
  };
}

/** A permission on Rustrak's data, in words; its key when this build does not know it. */
export function useCoreLabel(): (permission: string) => string {
  const t = useTranslations('settings');
  return (permission) => {
    const key = CORE_LABELS[permission];
    return key ? t(key) : permission;
  };
}

/** What an update asks for beyond its installed version, one line each. */
export function PluginAsks({ asks }: { asks: Ask[] }) {
  const t = useTranslations('settings');
  const coreLabel = useCoreLabel();
  const integrationLabel = useIntegrationLabel();
  const line = (ask: Ask) => {
    switch (ask.kind) {
      case 'core':
        return coreLabel(ask.value);
      case 'host':
        return t('plugins.approve.host', { host: ask.value });
      case 'hostSetting':
        return t('plugins.approve.hostSetting', { setting: ask.value });
      case 'event':
        return t('plugins.approve.event', { event: ask.value });
      case 'integration':
        return t('plugins.approve.integration', {
          integration: integrationLabel(ask.value),
        });
      case 'mcpTool':
        return t('plugins.approve.mcpTool', { tool: ask.value });
      case 'direct':
        return t('plugins.approve.direct', {
          integration: integrationLabel(ask.value),
        });
    }
  };
  return (
    <div className="flex flex-col gap-2">
      <p>{t('plugins.approve.description')}</p>
      <ul className="list-disc ps-5">
        {asks.map((ask) => (
          <li key={`${ask.kind}:${ask.value}`}>{line(ask)}</li>
        ))}
      </ul>
    </div>
  );
}

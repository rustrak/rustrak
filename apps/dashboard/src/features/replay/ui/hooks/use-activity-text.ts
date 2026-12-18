import { urlPath } from '@rustrak/ui';
import { useCallback } from 'react';
import type { ActivityItem } from '@/features/replay/lib/activity';
import { useTranslations } from '@/shared/i18n/use-translations';

/** A breadcrumb's category to the name of it. */
const CRUMB_KIND = {
  'ui.input': 'input',
  'ui.deadClick': 'deadClick',
  'ui.rageClick': 'rageClick',
  'ui.tap': 'tap',
  'ui.swipe': 'swipe',
  'ui.scroll': 'scroll',
  'app.foreground': 'foreground',
  'app.background': 'background',
  'device.connectivity': 'connectivity',
  'device.battery': 'battery',
  'device.orientation': 'orientation',
} as const;

/** What an item is called and what it says, for its row and its mark. */
export function useActivityText() {
  const t = useTranslations('replays.panels');
  return useCallback(
    (item: ActivityItem): { label: string; detail: string } => {
      switch (item.kind) {
        case 'action': {
          const { category, message } = item.crumb;
          const kind =
            CRUMB_KIND[category as keyof typeof CRUMB_KIND] ?? 'click';
          return { label: t(`crumb.${kind}`), detail: message };
        }
        case 'error':
          return {
            label: item.error.calculated_type || t('error'),
            detail: item.error.calculated_value,
          };
        case 'console':
          return { label: '', detail: item.message.message };
        case 'network': {
          const { method, status, url } = item.request;
          return {
            label: [method, status].filter(Boolean).join(' '),
            detail: urlPath(url),
          };
        }
      }
    },
    [t],
  );
}

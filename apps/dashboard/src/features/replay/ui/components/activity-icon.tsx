import { cn } from '@rustrak/ui';
import { type ActivityItem, itemTone } from '@/features/replay/lib/activity';
import { ACTIVITY_ICON } from './activity-icons';

export function ActivityIcon({ item }: { item: ActivityItem }) {
  const Icon = ACTIVITY_ICON[item.kind];
  const tone = itemTone(item);
  return (
    <Icon
      size="lg"
      className={cn(
        'shrink-0 text-fg-ghost',
        tone === 'error' && 'text-sev-error-fg',
        tone === 'warning' && 'text-sev-warning-fg',
      )}
    />
  );
}

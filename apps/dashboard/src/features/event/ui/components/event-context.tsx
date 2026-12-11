import { useTranslations } from '@/shared/i18n/use-translations';
import type { AttributeGroup } from '@/shared/lib/attributes';
import { AttributeCards } from '@/shared/ui/components/attribute-groups';

interface EventContextProps {
  /** The user, each context and the packages, from `readEventPayload`. */
  groups: AttributeGroup[];
}

/**
 * The Context section: one card per group, the same cards a log's attributes
 * use, so a key and its value read the same on every page.
 */
export function EventContext({ groups }: EventContextProps) {
  const t = useTranslations('events');

  if (groups.length === 0) {
    return (
      <div className="text-center py-12 text-fg-subtle">
        {t('context.empty')}
      </div>
    );
  }

  return (
    <AttributeCards
      groups={groups.map((group) => ({
        ...group,
        name:
          group.name === 'user'
            ? t('context.user')
            : group.name === 'modules'
              ? t('context.packages')
              : formatContextName(group.name),
      }))}
    />
  );
}

function formatContextName(name: string): string {
  return name.replace(/_/g, ' ').replace(/\b\w/g, (c) => c.toUpperCase());
}

import { parseFilterQuery, QueryBar, type QueryField } from '@rustrak/ui';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { logQueries } from '@/features/log/api/queries';
import {
  attributeQuery,
  attributeVariants,
  LOG_LEVELS,
  type LogLevel,
} from '@/features/log/model/log-view';
import { useTranslations } from '@/shared/i18n/use-translations';

export interface LogSearchValue {
  q?: string;
  level?: LogLevel;
  trace?: string;
}

const BOOLEAN_OPTIONS = [
  { value: 'true', label: 'true' },
  { value: 'false', label: 'false' },
];

/**
 * The logs' search bar: free text searches the message, `level:` keeps one
 * level, `trace:` one trace, and every attribute the project's logs carry is
 * a field of its own under "Attributes", typed as Sentry types it -- the
 * same syntax, so the habit carries over. Attribute filters travel inside
 * `q`, which is what the server reads them from.
 */
export function LogSearch({
  projectId,
  value,
  onChange,
}: {
  projectId: number;
  value: LogSearchValue;
  onChange: (next: LogSearchValue) => void;
}) {
  const t = useTranslations('logs');
  const queryClient = useQueryClient();
  const attributes = useQuery(logQueries.attributes(projectId)).data ?? [];
  const variants = attributeVariants(attributes);

  const fields: QueryField[] = [
    {
      key: 'level',
      label: t('level'),
      variant: 'options',
      multiple: false,
      options: LOG_LEVELS.map((level) => ({
        value: level,
        label: t(`levels.${level}`),
      })),
    },
    { key: 'trace', label: t('trace'), variant: 'text' },
    ...attributes
      .filter((attribute) => attribute.key in variants)
      .map(
        (attribute): QueryField => ({
          key: attribute.key,
          label: attribute.key,
          description: t(`attributeTypes.${attribute.type}`),
          group: t('attributes'),
          variant: variants[attribute.key] ?? 'options',
          // Several values of a string are one OR, as `key:[a,b]` in
          // Sentry; a boolean is one or the other.
          multiple: attribute.type !== 'boolean',
          ...(attribute.type === 'boolean'
            ? { options: BOOLEAN_OPTIONS }
            : attribute.type === 'string'
              ? {
                  loadOptions: async () =>
                    (
                      await queryClient.fetchQuery(
                        logQueries.attributeValues(projectId, attribute.key),
                      )
                    ).map((option) => ({ value: option, label: option })),
                }
              : {}),
        }),
      ),
  ];

  const parsed = parseFilterQuery(value.q ?? '', variants);

  return (
    <QueryBar
      // A field's values are cached by its key: another project's bar starts
      // over rather than offering this one's.
      key={projectId}
      className="min-w-0 max-sm:basis-full"
      fields={fields}
      filters={[
        ...(value.level ? [{ id: 'level', value: [value.level] }] : []),
        ...(value.trace ? [{ id: 'trace', value: value.trace }] : []),
        ...parsed.filters,
      ]}
      search={parsed.search}
      placeholder={t('search')}
      onChange={(next) => {
        const level = next.filters.find((f) => f.id === 'level')?.value;
        const trace = next.filters.find((f) => f.id === 'trace')?.value;
        onChange({
          q: attributeQuery(next.filters, next.search, variants),
          level: Array.isArray(level)
            ? LOG_LEVELS.find((l) => l === level[0])
            : undefined,
          trace: typeof trace === 'string' && trace ? trace : undefined,
        });
      }}
    />
  );
}

export interface AttributeGroup {
  /** What the keys start with before their first dot; '' for bare keys. */
  name: string;
  attributes: { key: string; value: string }[];
}

/**
 * An item's attributes (a log's, a metric sample's) as Sentry's attribute
 * tree shows them: grouped by namespace (`sentry.`, `user.`...), bare keys
 * first, each value as text. They carry the OTel-style typed map
 * (`{ value, type }`); anything else is shown as JSON.
 */
export function attributeGroups(attributes: unknown): AttributeGroup[] {
  const groups = new Map<string, AttributeGroup['attributes']>();
  const entries = Object.entries((attributes ?? {}) as Record<string, unknown>);
  for (const [key, raw] of entries.sort(([a], [b]) => a.localeCompare(b))) {
    const dot = key.indexOf('.');
    const name = dot > 0 ? key.slice(0, dot) : '';
    const group = groups.get(name) ?? [];
    group.push({ key, value: attributeText(raw) });
    groups.set(name, group);
  }
  return [...groups]
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([name, attributes]) => ({ name, attributes }));
}

function attributeText(raw: unknown): string {
  const value =
    raw !== null && typeof raw === 'object' && 'value' in raw
      ? (raw as { value: unknown }).value
      : raw;
  return typeof value === 'string' ? value : JSON.stringify(value);
}

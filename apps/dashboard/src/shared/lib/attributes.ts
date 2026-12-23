import type { MetaTree } from '@/shared/lib/meta';

export interface AttributeGroup {
  /** Tells two groups of the same name apart; the name when absent. */
  id?: string;
  /** What the keys start with before their first dot; '' for bare keys. */
  name: string;
  /** Each value as sent, so a nested one can be shown as a tree. */
  /** `meta`: what data scrubbing changed in a value and in it. */
  attributes: { key: string; value: unknown; meta?: MetaTree }[];
}

/**
 * An item's attributes (a log's, a metric sample's) as Sentry's attribute
 * tree shows them: grouped by namespace (`sentry.`, `user.`...), bare keys
 * first. They carry the OTel-style typed map (`{ value, type }`), unwrapped
 * here; anything else is kept as it came.
 */
export function attributeGroups(attributes: unknown): AttributeGroup[] {
  const groups = new Map<string, AttributeGroup['attributes']>();
  const entries = Object.entries((attributes ?? {}) as Record<string, unknown>);
  for (const [key, raw] of entries.sort(([a], [b]) => a.localeCompare(b))) {
    const dot = key.indexOf('.');
    const name = dot > 0 ? key.slice(0, dot) : '';
    const group = groups.get(name) ?? [];
    group.push({ key, value: unwrap(raw) });
    groups.set(name, group);
  }
  return [...groups]
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([name, attributes]) => ({ name, attributes }));
}

function unwrap(raw: unknown): unknown {
  return raw !== null && typeof raw === 'object' && 'value' in raw
    ? (raw as { value: unknown }).value
    : raw;
}

/** A value as one line of text: strings as they are, the rest as JSON. */
export function attributeText(value: unknown): string {
  return typeof value === 'string' ? value : JSON.stringify(value);
}

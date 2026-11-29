import type { LogAttribute, LogsVolumeResponse } from '@rustrak/client';
import { type FilterVariants, formatFilterQuery } from '@rustrak/ui';
import type { ColumnFiltersState } from '@tanstack/react-table';

/** The six levels, least severe first. */
export const LOG_LEVELS = [
  'trace',
  'debug',
  'info',
  'warn',
  'error',
  'fatal',
] as const;

export type LogLevel = (typeof LOG_LEVELS)[number];

/**
 * The volume as bars of four bands. `fatal` folds into error and `trace`
 * into debug, as the overview's chart folds them: as bands of their own they
 * sit too close to their neighbour's colour to be told apart.
 */
export function volumeBars(points: LogsVolumeResponse) {
  return points.map((p) => ({
    t: Date.parse(p.bucket),
    debug: p.trace + p.debug,
    info: p.info,
    warn: p.warn,
    error: p.error + p.fatal,
  }));
}

/** A `key:value` term, which the server reads as an attribute filter. */
// An empty one (`key:[]`, `key:""`) is text to the server, so it stays; a
// quoted value runs to its closing quote, past any `\"` inside.
const ATTRIBUTE_FILTER =
  /(^|\s)[A-Za-z0-9_.-]+:(?!(?:\[\]|"")(?:\s|$))("(?:\\.|[^"\\])*"|\S+)(?=\s|$)/g;

/**
 * `text` cut where it holds `query`'s message search, ignoring case, the
 * matches marked. Attribute filters are not part of it; once they are taken
 * out the rest is single-spaced, as the server joins it.
 */
export function matchParts(
  text: string,
  query: string,
): { text: string; match: boolean }[] {
  const rest = query.replace(ATTRIBUTE_FILTER, ' ');
  const needle = (
    rest === query ? query : rest.trim().split(/\s+/).join(' ')
  ).trim();
  if (!needle) return [{ text, match: false }];
  // Matched on the text itself, not a lowercased copy: some letters lowercase
  // longer (`İ`), and positions read off the copy would shift.
  const pattern = new RegExp(
    needle.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'),
    'giu',
  );
  const parts: { text: string; match: boolean }[] = [];
  let from = 0;
  for (const found of text.matchAll(pattern)) {
    const at = found.index;
    if (at > from) parts.push({ text: text.slice(from, at), match: false });
    parts.push({ text: found[0], match: true });
    from = at + found[0].length;
  }
  if (from < text.length) parts.push({ text: text.slice(from), match: false });
  return parts;
}

export interface AttributeGroup {
  /** What the keys start with before their first dot; '' for bare keys. */
  name: string;
  attributes: { key: string; value: string }[];
}

/**
 * A log's attributes as Sentry's attribute tree shows them: grouped by
 * namespace (`sentry.`, `user.`...), bare keys first, each value as text.
 * Logs carry the OTel-style typed map (`{ value, type }`); anything else is
 * shown as JSON.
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

/** `value` as a quoted search value, its own quotes and backslashes escaped. */
function quote(value: string): string {
  return `"${value.replace(/\\/g, '\\\\').replace(/"/g, '\\"')}"`;
}

/** The bar's own fields; an attribute of the same name is left to them. */
const BAR_FIELDS = new Set(['level', 'trace']);

/**
 * How the bar filters each attribute, by its type as Sentry groups them: a
 * string picks one of its values, a number takes a range, a boolean picks
 * `true` or `false`.
 */
export function attributeVariants(attributes: LogAttribute[]): FilterVariants {
  return Object.fromEntries(
    attributes
      .filter((attribute) => !BAR_FIELDS.has(attribute.key))
      .map((attribute) => [
        attribute.key,
        attribute.type === 'number' ? 'range' : 'options',
      ]),
  );
}

/**
 * The `query` the server reads: the attribute filters as `key:value` terms,
 * then the message search as typed -- unquoted, since the server searches the
 * message for the words themselves. `undefined` when nothing is asked.
 */
export function attributeQuery(
  filters: ColumnFiltersState,
  search: string,
  variants: FilterVariants,
): string | undefined {
  const terms = filters
    .filter((filter) => filter.id in variants)
    .map((filter) =>
      // Picked values are quoted whatever they hold, so `10..20`, `>1000` or
      // `[foo]` is the string itself and never a range, a comparison or a
      // list to the server.
      variants[filter.id] === 'options' && Array.isArray(filter.value)
        ? filter.value.length
          ? `${filter.id}:${quote(filter.value.join(','))}`
          : ''
        : formatFilterQuery([filter], '', variants),
    );
  return [...terms, search.trim()].filter(Boolean).join(' ') || undefined;
}

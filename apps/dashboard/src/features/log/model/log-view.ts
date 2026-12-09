import type { LogAttribute, LogsVolumeResponse } from '@rustrak/client';
import { type FilterVariants, formatFilterQuery } from '@rustrak/ui';
import type { ColumnFiltersState } from '@tanstack/react-table';
import { type AnsiStyle, ansiSpans } from '@/shared/lib/ansi';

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

export interface MessagePart {
  text: string;
  match: boolean;
  /** The ANSI style in force where the run came from. */
  style: AnsiStyle;
  /** Where the run starts in the plain text: its identity in the message. */
  offset: number;
}

/**
 * A log body as the list draws it: its ANSI colours, cut again where the
 * search matched.
 *
 * The match is found in the **plain** text and then mapped back onto the runs,
 * because that is the text the reader sees and the text the server searched.
 * Matching each run on its own would miss a term that a colour change splits
 * in two, which is exactly what a highlighted `error:` in a log line looks
 * like.
 */
export function messageParts(text: string, query: string): MessagePart[] {
  const spans = ansiSpans(text);
  // One span is the common case -- a message with no escapes, or one coloured
  // all the way through -- but its text is the *parsed* text, not `text`: the
  // escapes are gone and an erased progress bar's line is not there either.
  if (spans.length === 1) {
    let offset = 0;
    return matchParts(spans[0].text, query).map((part) => {
      const at = offset;
      offset += part.text.length;
      return { ...part, style: spans[0].style, offset: at };
    });
  }

  // Each character of the plain text, and which run it came from.
  let plain = '';
  const run: number[] = [];
  for (const [index, span] of spans.entries()) {
    plain += span.text;
    for (let i = 0; i < span.text.length; i++) run.push(index);
  }

  const parts: MessagePart[] = [];
  let from = 0;
  for (const part of matchParts(plain, query)) {
    const end = from + part.text.length;
    let at = from;
    while (at < end) {
      const index = run[at];
      let next = at;
      while (next < end && run[next] === index) next += 1;
      parts.push({
        text: plain.slice(at, next),
        match: part.match,
        style: spans[index].style,
        offset: at,
      });
      at = next;
    }
    from = end;
  }
  return parts;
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

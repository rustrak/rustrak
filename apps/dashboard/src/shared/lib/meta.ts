/**
 * An event's `_meta`: what the server scrubbed in it, by which rule and how,
 * laid out as Relay lays it out. A value's own annotation sits under `""`
 * at the value's path.
 */

/** `[rule, kind]`, or `[rule, kind, start, end]` with byte offsets. */
export type Remark = [string, string, number?, number?];

export interface MetaNode {
  rem?: Remark[];
  len?: number;
}

export interface Chunk {
  text: string;
  remark?: { rule: string; kind: string };
}

/** A value's annotations and those of everything in it: `_meta`, or a part. */
export type MetaTree = Record<string, unknown>;

/**
 * Where an item read off an event (an exception, a frame, a crumb) keeps
 * its part of `_meta`: a symbol, so copying the item as JSON leaves it out.
 */
export const META = Symbol('meta');

/** The part of `tree` for the value at `path` under it. */
export function metaTreeAt(
  tree: unknown,
  path: (string | number)[],
): MetaTree | undefined {
  let node = tree;
  for (const key of path) {
    if (node === null || typeof node !== 'object') return undefined;
    node = (node as MetaTree)[String(key)];
  }
  return node !== null && typeof node === 'object'
    ? (node as MetaTree)
    : undefined;
}

/**
 * The annotation of the value `tree` is for, if it has one. An SDK can send
 * any `_meta`: only remarks shaped as remarks are kept.
 */
export function nodeOf(tree: MetaTree | undefined): MetaNode | undefined {
  const node = tree?.[''];
  if (node === null || typeof node !== 'object') return undefined;
  const { rem } = node as { rem?: unknown };
  return {
    ...(node as MetaNode),
    rem: Array.isArray(rem) ? rem.filter(isRemark) : [],
  };
}

function isRemark(remark: unknown): remark is Remark {
  return (
    Array.isArray(remark) &&
    typeof remark[0] === 'string' &&
    typeof remark[1] === 'string' &&
    remark.slice(2).every((n) => typeof n === 'number')
  );
}

/** Whether scrubbing changed anything in `tree`, at any depth. */
export function scrubbedIn(tree: MetaTree | undefined): boolean {
  if (!tree) return false;
  return Object.entries(tree).some(([key, child]) =>
    key === ''
      ? Boolean(nodeOf(tree)?.rem?.length)
      : scrubbedIn(metaTreeAt(child, [])),
  );
}

/** The annotation of the value at `path` in `event`, if it has one. */
export function metaAt(
  event: Record<string, unknown>,
  path: (string | number)[],
): MetaNode | undefined {
  return nodeOf(metaTreeAt(event._meta, path));
}

/**
 * `text` cut where its remarks say a rule redacted it, as Sentry's chunks
 * cut it. A remark without a range covers the whole value. `clean` runs on
 * each piece once cut (taking out color codes, whose bytes the ranges
 * count); a plain piece it empties is left out.
 */
export function chunksOf(
  text: string,
  meta: MetaNode | undefined,
  clean: (text: string) => string = (t) => t,
): Chunk[] {
  const chunks = cut(text, meta);
  const cleaned = chunks
    .map((chunk) => ({ ...chunk, text: clean(chunk.text) }))
    .filter((chunk, _, all) => chunk.remark || chunk.text || all.length === 1);
  // A range inside what `clean` takes out (a mask in a color code) would
  // leave half of it: then the text is shown as it is, as Sentry shows it.
  const same = cleaned.map((c) => c.text).join('') === clean(text);
  return same ? cleaned : chunks;
}

function cut(text: string, meta: MetaNode | undefined): Chunk[] {
  const remarks = meta?.rem ?? [];
  const whole = remarks.find((r) => r[2] === undefined);
  if (whole) return [{ text, remark: { rule: whole[0], kind: whole[1] } }];
  const bytes = new TextEncoder().encode(text);
  const decode = (from: number, to: number) =>
    new TextDecoder().decode(bytes.slice(from, to));
  const chunks: Chunk[] = [];
  let pos = 0;
  for (const [rule, kind, start = 0, end = 0] of remarks) {
    // A range that no longer fits (an SDK's, on the text it sent), that
    // overlaps one before it or that cuts a character in two is left out;
    // the rest still count.
    if (start < pos || end > bytes.length || end < start) continue;
    if (inside(bytes, start) || inside(bytes, end)) continue;
    if (start > pos) chunks.push({ text: decode(pos, start) });
    chunks.push({ text: decode(start, end), remark: { rule, kind } });
    pos = end;
  }
  if (pos < bytes.length || chunks.length === 0) {
    chunks.push({ text: decode(pos, bytes.length) });
  }
  return chunks;
}

const METHODS: Record<string, string> = {
  a: 'annotated',
  x: 'removed',
  s: 'replaced',
  m: 'masked',
  p: 'pseudonymized',
  e: 'encrypted',
};

/**
 * How a remark's rule changed the value and where it was set: the
 * instance's rules are named `organization:`, as Sentry names an
 * organization's; every other one, built-in ones included, is the
 * project's, as Sentry reads them.
 */
export function remarkOf(remark: { rule: string; kind: string }) {
  return {
    method: METHODS[remark.kind] ?? 'annotated',
    source: remark.rule.startsWith('organization:') ? 'instance' : 'project',
  } as const;
}

/** Whether byte `at` falls inside a UTF-8 character rather than at its start. */
function inside(bytes: Uint8Array, at: number) {
  return at < bytes.length && (bytes[at] & 0xc0) === 0x80;
}

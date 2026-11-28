/**
 * Relative change from `previous` to `current`.
 *
 * Returns `null` when there is nothing to compare against: no previous window
 * at all (an all-time request), or a previous window of zero, where any
 * increase is an undefined percentage rather than "+100%".
 */
export function percentChange(
  current: number,
  previous: number | null,
): number | null {
  if (previous === null || previous === 0) {
    return null;
  }
  return (current - previous) / previous;
}

/** Whether a series' buckets are a day or wider, read from its first two. */
export function isDaily(buckets: readonly { bucket: string }[]): boolean {
  const [first, second] = buckets;
  return first && second
    ? Date.parse(second.bucket) - Date.parse(first.bucket) >= 86_400_000
    : false;
}

/**
 * A duration on a chart axis: whole milliseconds, or seconds to one place.
 * `number` writes the figure, `format.number` for the reader's language
 * (`1,3 s` in French).
 */
export function axisDuration(
  ms: number,
  number: (
    value: number,
    options: { maximumFractionDigits: number },
  ) => string = (value, { maximumFractionDigits }) =>
    String(Number(value.toFixed(maximumFractionDigits))),
): string {
  if (ms < 1000) return `${number(ms, { maximumFractionDigits: 0 })} ms`;
  return `${number(ms / 1000, { maximumFractionDigits: 1 })} s`;
}

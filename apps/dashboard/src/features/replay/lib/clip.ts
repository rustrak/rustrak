/** How much of what led to the moment a clip opens on. */
const LEAD_MS = 5_000;

/**
 * Where a clip of a recording from `first` to `last` opens to show `at`, all
 * Unix milliseconds: a few seconds before it, and on the recording's last
 * seconds when it came after them (a feedback sent once recording stopped).
 */
export function clipStart(first: number, last: number, at: number): number {
  return Math.max(0, Math.min(at, last) - first - LEAD_MS);
}

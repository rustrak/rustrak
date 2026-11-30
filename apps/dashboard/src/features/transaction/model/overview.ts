import type { TransactionsGetOverviewData } from '@rustrak/client';

export type TransactionKind = NonNullable<
  NonNullable<TransactionsGetOverviewData['query']>['kind']
>;

/** What a figure measures, which says how its change reads. */
export type FigureKind = 'calls' | 'latency' | 'failures';

/**
 * How far a figure moved since the window before: relative for calls and
 * latency, in points for the failure rate. `worse` only when it moved the
 * wrong way by more than noise: 10% slower, or a point more failures. More
 * or fewer calls is never worse by itself. `null` with nothing to compare:
 * the window before had no calls.
 */
export function change(
  figure: FigureKind,
  current: number,
  previous: number | null,
): { delta: number; worse: boolean } | null {
  if (previous === null) return null;
  if (figure === 'failures') {
    const delta = current - previous;
    return { delta, worse: delta >= 0.01 };
  }
  if (previous === 0) return null;
  const delta = (current - previous) / previous;
  return { delta, worse: figure === 'latency' && delta >= 0.1 };
}

/** `?kind=` as typed search: `all` is the default, so it stays out. */
export function kindParam(value: unknown): TransactionKind | undefined {
  return value === 'web' || value === 'jobs' ? value : undefined;
}

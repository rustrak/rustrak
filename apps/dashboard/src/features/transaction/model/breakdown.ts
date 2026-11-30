import type { TimeBreakdownResponse } from '@rustrak/client';

export type BreakdownPart = 'db' | 'http' | 'cache' | 'template' | 'app';

/**
 * Where a call's time goes, part by part: only the parts that take any, the
 * biggest first, each with its share of the time measured. Parts can run at
 * once (a query while an HTTP call waits), so they can add up to more than
 * the call: the shares are of their sum, and always add up to one.
 */
export function breakdownParts(
  b: TimeBreakdownResponse,
): { part: BreakdownPart; ms: number; share: number }[] {
  if (b.sampled === 0 || b.avg_ms <= 0) return [];
  const parts: [BreakdownPart, number][] = [
    ['db', b.db_ms],
    ['http', b.http_ms],
    ['cache', b.cache_ms],
    ['template', b.template_ms],
    ['app', b.app_ms],
  ];
  const taken = parts.filter(([, ms]) => ms > 0);
  const measured = taken.reduce((sum, [, ms]) => sum + ms, 0);
  return taken
    .sort((a, b) => b[1] - a[1])
    .map(([part, ms]) => ({ part, ms, share: ms / measured }));
}

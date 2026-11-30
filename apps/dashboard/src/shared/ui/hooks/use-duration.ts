import { formatSpanDuration } from '@rustrak/ui';
import { useCallback } from 'react';
import { useFormatter, useLocale } from 'use-intl';
import { axisDuration } from '@/shared/lib/chart-format';

/**
 * `formatSpanDuration` in the reader's language: `1,27 s` in French, as the
 * page's other figures are. It changes only with the language, so a table's
 * columns may close over it.
 */
export function useDuration(): (ms: number) => string {
  const locale = useLocale();
  return useCallback((ms: number) => formatSpanDuration(ms, locale), [locale]);
}

/** {@link axisDuration} in the reader's language, for a chart's axis. */
export function useAxisDuration(): (ms: number) => string {
  const format = useFormatter();
  return (ms) => axisDuration(ms, format.number);
}

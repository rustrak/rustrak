import { useFormatter } from 'use-intl';
import { formatRunDuration } from '@/features/monitor/lib/duration';

/** {@link formatRunDuration} in the reader's language: `12,5s` in French. */
export function useRunDuration(): (ms: number) => string {
  const format = useFormatter();
  return (ms) => formatRunDuration(ms, format.number);
}

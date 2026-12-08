import type { QueryStatsResponse } from '@rustrak/client';
import { useTranslations } from '@/shared/i18n/use-translations';
import { Link } from '@/shared/ui/components/link';
import { useDuration } from '@/shared/ui/hooks/use-duration';
import { useStableFormatter } from '@/shared/ui/hooks/use-stable-formatter';

/**
 * The queries that take the most database time, as Sentry's backend
 * overview shows them: each with its share of that time, opening its page.
 */
export function TopQueries({
  queries,
  href,
}: {
  queries: QueryStatsResponse[];
  href: (query: QueryStatsResponse) => string;
}) {
  const t = useTranslations('performance.overview.topQueries');
  const format = useStableFormatter();
  const duration = useDuration();
  if (queries.length === 0) {
    return <p className="py-6 text-fg-muted text-meta">{t('empty')}</p>;
  }
  return (
    <ol className="flex flex-col">
      {queries.map((query) => (
        <li key={query.group}>
          <Link
            href={href(query)}
            className="flex items-center gap-3 rounded-md px-2 py-1.5 hover:bg-surface-hover"
          >
            <span
              className="min-w-0 flex-1 truncate font-mono text-fg text-mono"
              title={query.shape}
            >
              {query.shape}
            </span>
            <span className="h-1.5 w-24 shrink-0 overflow-hidden rounded-pill bg-surface-chip max-sm:hidden">
              <span
                className="block h-full rounded-pill bg-chart-1"
                style={{ width: `${Math.max(query.time_share * 100, 1.5)}%` }}
              />
            </span>
            <span className="w-11 shrink-0 text-right text-fg-secondary text-meta tabular-nums">
              {format.number(query.time_share, {
                style: 'percent',
                maximumFractionDigits: query.time_share < 0.1 ? 1 : 0,
              })}
            </span>
            <span className="w-16 shrink-0 text-right text-fg-secondary text-meta tabular-nums">
              {duration(query.total_ms)}
            </span>
          </Link>
        </li>
      ))}
    </ol>
  );
}

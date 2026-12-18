import { formatClock, RailBlock, Skeleton } from '@rustrak/ui';
import { useQuery } from '@tanstack/react-query';
import { replayQueries } from '@/features/replay/api/queries';
import { useTranslations } from '@/shared/i18n/use-translations';
import { Link } from '@/shared/ui/components/link';
import { QueryState } from '@/shared/ui/components/query-state';
import { usePermissionsLater } from '@/shared/ui/hooks/use-permissions';

/**
 * The transactions of the traces the replay recorded, each a bar where it
 * ran on the replay's timeline: a row moves the playhead to it, its name
 * opens it with its spans. Nothing when none was received, or for who may
 * not see the project's performance.
 */
export function ReplayTrace({
  projectId,
  replayId,
  start,
  total,
  onSeek,
}: {
  projectId: number;
  replayId: string;
  /** When the recording started, in ms, and how long it ran. */
  start: number;
  total: number;
  onSeek: (offset: number) => void;
}) {
  const t = useTranslations('replays');
  const allowed = usePermissionsLater().can('performance', 'read', projectId);
  const query = useQuery({
    ...replayQueries.traces(projectId, replayId),
    enabled: allowed,
  });
  if (!allowed) return null;
  return (
    <QueryState
      query={query}
      title={t('trace.failed')}
      placeholder={<Skeleton className="m-4 h-24" />}
    >
      {(transactions) =>
        transactions.length === 0 ? null : (
          <RailBlock title={t('panels.trace')}>
            <ul className="flex flex-col gap-3 text-meta">
              {transactions.map((txn) => {
                const from = Math.max(
                  0,
                  Date.parse(txn.start_timestamp ?? txn.timestamp) - start,
                );
                const length = txn.duration_ms ?? 0;
                const span = Math.max(total, 1);
                return (
                  <li key={txn.id} className="flex flex-col gap-1.5">
                    <span className="flex items-baseline gap-2">
                      <Link
                        href={`/projects/${projectId}/performance/${txn.id}`}
                        className="min-w-0 truncate font-mono text-fg-secondary hover:underline"
                      >
                        {txn.transaction_name}
                      </Link>
                      <span className="shrink-0 text-fg-subtle">{txn.op}</span>
                      <button
                        type="button"
                        onClick={() => onSeek(from)}
                        className="ml-auto shrink-0 text-fg-subtle tabular-nums hover:text-fg"
                      >
                        {formatClock(from / 1000)} · {Math.round(length)} ms
                      </button>
                    </span>
                    <span className="relative h-1 rounded-full bg-surface-selected">
                      <span
                        className="absolute inset-y-0 min-w-0.5 rounded-full bg-chart-1"
                        style={{
                          left: `${Math.min(100, (from / span) * 100)}%`,
                          // Cut where the replay ends, not past it.
                          width: `${Math.max(0, Math.min(length, span - from) / span) * 100}%`,
                        }}
                      />
                    </span>
                  </li>
                );
              })}
            </ul>
          </RailBlock>
        )
      }
    </QueryState>
  );
}

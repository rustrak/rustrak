import type { Replay } from '@rustrak/client';
import { formatClock } from '@rustrak/ui';
import { replayHref } from '@/features/replay/lib/href';
import { useTranslations } from '@/shared/i18n/use-translations';
import { Link } from '@/shared/ui/components/link';
import { RelativeTime } from '@/shared/ui/components/relative-time';

/** The latest replays that recorded one of an issue's errors. */
export function IssueReplays({
  projectId,
  issueId,
  replays,
  total,
}: {
  projectId: number;
  issueId: string;
  replays: Replay[];
  /** Every replay of the issue, of which `replays` are the latest. */
  total: number;
}) {
  const t = useTranslations('replays');
  return (
    <div className="flex flex-col gap-2">
      <ul className="flex flex-col gap-1">
        {replays.map((replay) => (
          <li key={replay.id}>
            <Link
              href={replayHref(projectId, replay.id)}
              className="flex items-center justify-between gap-2 rounded-sm text-meta hover:text-fg"
            >
              <span className="text-fg-secondary">
                <RelativeTime at={replay.started_at} />
              </span>
              <span className="text-fg-subtle tabular-nums">
                {formatClock(replay.duration)} ·{' '}
                {t('errorCount', { count: replay.count_errors })}
              </span>
            </Link>
          </li>
        ))}
      </ul>
      <Link
        href={`/projects/${projectId}/replays?issue=${issueId}`}
        className="text-fg-brand text-meta hover:underline"
      >
        {t('seeAll', { count: total })}
      </Link>
    </div>
  );
}

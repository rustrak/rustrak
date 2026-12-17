import type { ReplayError } from '@rustrak/client';
import { Button, ReplaysIcon, Skeleton } from '@rustrak/ui';
import { useQuery } from '@tanstack/react-query';
import { type ReactNode, useMemo } from 'react';
import { replayQueries } from '@/features/replay/api/queries';
import { clipStart } from '@/features/replay/lib/clip';
import { replayHref } from '@/features/replay/lib/href';
import { recordingEnd, replayEvents } from '@/features/replay/lib/recording';
import { useReplayActivity } from '@/features/replay/ui/hooks/use-replay-activity';
import { useReplayer } from '@/features/replay/ui/hooks/use-replayer';
import { useTranslations } from '@/shared/i18n/use-translations';
import { Link } from '@/shared/ui/components/link';
import { ReplayPlayer } from './replay-player';

/**
 * The replay an error was sent from, opened a few seconds before it, beside
 * the event: what the user did right before it broke. Nothing at all, `frame`
 * included, when the replay was not kept.
 */
export function ReplayClip({
  projectId,
  replayId,
  errorAt,
  frame = (clip) => clip,
}: {
  projectId: number;
  replayId: string;
  /** When the error happened, as a Unix time in milliseconds. */
  errorAt: number;
  /** What the clip sits in: its section and title. */
  frame?: (clip: ReactNode) => ReactNode;
}) {
  const replay = useQuery(replayQueries.detail(projectId, replayId));
  const recording = useQuery(replayQueries.recording(projectId, replayId));
  const errors = useQuery(replayQueries.errors(projectId, replayId));
  if (recording.isError || replay.isError) return null;
  if (!recording.data || !replay.data)
    return frame(<Skeleton className="h-96" />);
  return frame(
    <Clip
      projectId={projectId}
      replayId={replayId}
      errorAt={errorAt}
      startedAt={replay.data.started_at}
      segments={recording.data}
      errors={errors.data ?? []}
    />,
  );
}

function Clip({
  projectId,
  replayId,
  errorAt,
  startedAt,
  segments,
  errors,
}: {
  projectId: number;
  replayId: string;
  errorAt: number;
  startedAt: string;
  segments: unknown[][];
  errors: ReplayError[];
}) {
  const t = useTranslations('replays');
  const events = useMemo(
    () => replayEvents(segments, { started_at: startedAt }),
    [segments, startedAt],
  );
  const { visits, items } = useReplayActivity(events, errors);
  const first = events[0]?.timestamp ?? errorAt;
  const last = recordingEnd(events) ?? errorAt;
  const startAt = clipStart(first, last, errorAt);
  const player = useReplayer({ projectId, replayId, events, startAt });
  if (events.length < 2) return null;

  return (
    <div className="flex flex-col gap-3">
      <ReplayPlayer
        player={player}
        visits={visits}
        items={items}
        className="h-[32rem] overflow-hidden rounded-2xl border border-border-subtle"
      />
      <Button
        className="self-start"
        icon={ReplaysIcon}
        render={
          <Link
            href={`${replayHref(projectId, replayId)}?t=${Math.floor(startAt / 1000)}`}
          />
        }
      >
        {t('openReplay')}
      </Button>
    </div>
  );
}

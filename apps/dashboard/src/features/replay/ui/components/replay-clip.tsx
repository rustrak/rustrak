import type { Replay, ReplayError } from '@rustrak/client';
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
import { LoadFailure } from '@/shared/ui/components/load-failure';
import { usePermissionsLater } from '@/shared/ui/hooks/use-permissions';
import { ReplayPlayer } from './replay-player';

/**
 * The replay an error was sent from, opened a few seconds before it, beside
 * the event: what the user did right before it broke. Nothing at all, `frame`
 * included, when the replay was not kept or the reader may not watch it.
 */
export function ReplayClip(props: ClipProps) {
  const can = usePermissionsLater();
  if (!can.can('replays', 'read', props.projectId)) return null;
  return (
    <ReadClip
      {...props}
      withErrors={can.can('issues', 'read', props.projectId)}
    />
  );
}

interface ClipProps {
  projectId: number;
  replayId: string;
  /** When the error happened, as a Unix time in milliseconds. */
  errorAt: number;
  /** What the clip sits in: its section and title. */
  frame?: (clip: ReactNode) => ReactNode;
}

function ReadClip({
  projectId,
  replayId,
  errorAt,
  frame = (clip) => clip,
  withErrors,
}: ClipProps & { withErrors: boolean }) {
  const t = useTranslations('replays');
  const replay = useQuery(replayQueries.detail(projectId, replayId));
  const recording = useQuery(replayQueries.recording(projectId, replayId));
  // Its errors are issues': only who may see those gets their marks.
  const errors = useQuery({
    ...replayQueries.errors(projectId, replayId),
    enabled: withErrors,
  });
  if (replay.data && recording.data) {
    return frame(
      // A new moment of the same replay is a new clip, opened there.
      <Clip
        key={errorAt}
        projectId={projectId}
        replayId={replayId}
        errorAt={errorAt}
        replay={replay.data}
        segments={recording.data}
        errors={withErrors ? (errors.data ?? []) : []}
      />,
    );
  }
  const failed = [replay, recording].find((read) => read.isError);
  if (!failed?.error) return frame(<Skeleton className="h-96" />);
  // Not kept, or not this reader's: nothing to say. Anything else may pass.
  const { error } = failed.error;
  if (error.kind === 'not_found' || error.kind === 'forbidden') return null;
  return frame(
    <LoadFailure
      error={error}
      title={t('clipFailed')}
      notFoundOnMissing={false}
      onRetry={() => {
        void replay.refetch();
        void recording.refetch();
      }}
    />,
  );
}

function Clip({
  projectId,
  replayId,
  errorAt,
  replay,
  segments,
  errors,
}: {
  projectId: number;
  replayId: string;
  errorAt: number;
  replay: Replay;
  segments: unknown[][];
  errors: ReplayError[];
}) {
  const t = useTranslations('replays');
  const events = useMemo(
    () => replayEvents(segments, replay),
    [segments, replay],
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

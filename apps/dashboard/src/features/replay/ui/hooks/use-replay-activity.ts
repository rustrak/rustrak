import type { ReplayError } from '@rustrak/client';
import { useMemo } from 'react';
import { activityItems, pageVisits } from '@/features/replay/lib/activity';
import { replayFrames } from '@/features/replay/lib/frames';
import type { RecordedEvent } from '@/features/replay/lib/recording';

/** What a recording holds besides the picture, read once per recording. */
export function useReplayActivity(
  events: RecordedEvent[],
  errors: ReplayError[],
  firstUrl?: string,
) {
  const frames = useMemo(() => replayFrames(events), [events]);
  const visits = useMemo(
    () => pageVisits(frames.pages, events[0]?.timestamp ?? 0, firstUrl),
    [frames, events, firstUrl],
  );
  const items = useMemo(() => activityItems(frames, errors), [frames, errors]);
  return { frames, visits, items };
}

import { type RefObject, useEffect, useMemo, useRef, useState } from 'react';
import {
  type RecordedEvent,
  recordingEnd,
  videoSegments,
} from '@/features/replay/lib/recording';
import { Replayer } from '@/features/replay/lib/replayer/replayer';
import { idleSpans, type Span } from '@/features/replay/lib/replayer/track';
import { withBase } from '@/shared/lib/base-path';

/** The playhead is published in steps this long: ten renders a second. */
const STEP_MS = 100;

export interface ReplayerState {
  /** The box the recorded page is drawn in, scaled to fit it. */
  box: RefObject<HTMLDivElement | null>;
  playing: boolean;
  /** Where the playhead is, in milliseconds from the start. */
  time: number;
  /** How long the replay runs, in milliseconds. */
  total: number;
  /** When the recording started, as a Unix time in milliseconds. */
  start: number;
  speed: number;
  skipInactive: boolean;
  /** A phone's: a video, which has no quiet stretches to skip. */
  mobile: boolean;
  /** The stretches nobody did anything in, in milliseconds from the start. */
  idle: Span[];
  toggle: () => void;
  /** Moves the playhead, playing on if it was playing. */
  seek: (offset: number) => void;
  setSpeed: (speed: number) => void;
  setSkipInactive: (skip: boolean) => void;
}

/**
 * The player of a recording, made once its box exists and torn down with it:
 * it draws into the box by itself, outside React.
 */
export function useReplayer({
  projectId,
  replayId,
  events,
  startAt = 0,
}: {
  projectId: number;
  replayId: string;
  events: RecordedEvent[];
  /** Where the playhead starts, in milliseconds from the start. */
  startAt?: number;
}): ReplayerState {
  const box = useRef<HTMLDivElement>(null);
  const player = useRef<Replayer | null>(null);
  const [playing, setPlaying] = useState(false);
  const [time, setTime] = useState(startAt);
  const [speed, setSpeedState] = useState(1);
  const [skipInactive, setSkipState] = useState(true);
  const mobile = useMemo(() => videoSegments(events).length > 0, [events]);
  // What a player is built with: how this one opens and, once the recording
  // grew and needs another, how the one before was left.
  const opening = useRef({ startAt, playing, speed, skipInactive });
  const start = events[0]?.timestamp ?? 0;
  const total = (recordingEnd(events) ?? 0) - start;

  const idle = useMemo(
    () =>
      mobile
        ? []
        : idleSpans(events).map((span) => ({
            from: span.from - start,
            to: span.to - start,
          })),
    [events, mobile, start],
  );

  useEffect(() => {
    const root = box.current;
    if (!root || events.length < 2) return;
    const replayer = new Replayer(root, events, {
      ...opening.current,
      videoUrl: (segmentId) =>
        withBase(
          `/api/projects/${projectId}/replays/${replayId}/videos/${segmentId}`,
        ),
      // Up, not down: a seek to a row lands on it, not on the one before.
      onTime: (now) => setTime(Math.ceil(now / STEP_MS) * STEP_MS),
      onFinish: () => setPlaying(false),
    });
    player.current = replayer;
    return () => {
      opening.current = replayer.state();
      replayer.destroy();
      player.current = null;
    };
  }, [events, projectId, replayId]);

  const toggle = () => {
    const replayer = player.current;
    if (!replayer) return;
    if (playing) replayer.pause();
    else {
      // At the end, playing again starts over.
      if (time >= total) replayer.seek(0);
      replayer.play();
    }
    setPlaying(!playing);
  };

  return {
    box,
    playing,
    time,
    total,
    start,
    speed,
    skipInactive,
    mobile,
    idle,
    toggle,
    seek: (offset) => player.current?.seek(offset),
    setSpeed: (next) => {
      setSpeedState(next);
      player.current?.setSpeed(next);
    },
    setSkipInactive: (next) => {
      setSkipState(next);
      player.current?.setSkipInactive(next);
    },
  };
}

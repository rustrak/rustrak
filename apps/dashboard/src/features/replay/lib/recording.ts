/** One rrweb event, as the SDK recorded it. */
export interface RecordedEvent {
  type: number;
  timestamp: number;
  [key: string]: unknown;
}

function isEvent(value: unknown): value is RecordedEvent {
  if (typeof value !== 'object' || value === null) return false;
  const event = value as Record<string, unknown>;
  return typeof event.type === 'number' && typeof event.timestamp === 'number';
}

/**
 * The events of a replay's segments, as one list in time order: the player
 * expects them sorted, and a segment's buffer can reach back past the one
 * before it. A page nobody touched records nothing, so the last event can be
 * long before the session's end: `finished_at` closes the list there.
 *
 * The server corrects the dates of a device whose clock is wrong, but not its
 * recording: those events move to where the replay says it started.
 */
export function replayEvents(
  segments: unknown[][],
  replay: { started_at?: string; finished_at?: string } = {},
): RecordedEvent[] {
  const events = segments
    .flat()
    .filter(isEvent)
    .map(inMilliseconds)
    .sort((a, b) => a.timestamp - b.timestamp);
  const drift = Date.parse(replay.started_at ?? '') - events[0]?.timestamp;
  if (Math.abs(drift) >= MIN_CLOCK_DRIFT) {
    for (const event of events) move(event, drift);
  }
  const last = events.at(-1);
  const end = Date.parse(replay.finished_at ?? '');
  if (last && events.length > 1 && end > last.timestamp) {
    // An rrweb custom event (type 5), which changes nothing on the page.
    events.push({ type: 5, timestamp: end, data: {} });
  }
  return events;
}

/** Moves an event, and the times a span (a request, a memory sample) holds. */
function move(event: RecordedEvent, drift: number) {
  event.timestamp += drift;
  const data = event.data as
    | { tag?: string; payload?: Record<string, unknown> }
    | undefined;
  if (data?.tag !== 'performanceSpan' || !data.payload) return;
  const { startTimestamp, endTimestamp } = data.payload;
  // A copy: the recording belongs to the query cache. These are in seconds.
  event.data = {
    ...data,
    payload: {
      ...data.payload,
      startTimestamp: Number(startTimestamp) + drift / 1000,
      endTimestamp: Number(endTimestamp) + drift / 1000,
    },
  };
}

/** What the server's own correction starts at: 55 minutes. */
const MIN_CLOCK_DRIFT = 55 * 60_000;

/** Below this a timestamp is in seconds: in milliseconds it would be 1973. */
const SECONDS = 1e11;

/**
 * rrweb counts milliseconds, but the SDK's own events (its `performanceSpan`
 * ones) are stamped in seconds; read as milliseconds they land in 1970, and
 * the replay would run for decades.
 */
function inMilliseconds(event: RecordedEvent): RecordedEvent {
  const { timestamp } = event;
  return {
    ...event,
    timestamp: timestamp < SECONDS ? timestamp * 1000 : timestamp,
  };
}

/** The video of a phone's screen during a segment, as its SDK announces it. */
export interface VideoSegment {
  at: number;
  /** The segment's, which is what the video is asked for by. */
  id: number;
  /** Milliseconds. */
  duration: number;
  width: number;
  height: number;
}

/**
 * The videos a mobile replay is made of, in order; none for a browser's,
 * which records its pages instead.
 */
export function videoSegments(events: RecordedEvent[]): VideoSegment[] {
  return events.flatMap((event) => {
    const data = event.data as
      | { tag?: string; payload?: Record<string, unknown> }
      | undefined;
    if (data?.tag !== 'video' || !data.payload) return [];
    const { segmentId: id, duration, width, height } = data.payload;
    const valid =
      Number.isInteger(id) &&
      [duration, width, height].every((n) => Number(n) > 0);
    return valid
      ? [
          {
            at: event.timestamp,
            id: Number(id),
            duration: Number(duration),
            width: Number(width),
            height: Number(height),
          },
        ]
      : [];
  });
}

/** When the recording ends, as a Unix time in milliseconds. */
export function recordingEnd(events: RecordedEvent[]): number | undefined {
  const last = events.at(-1)?.timestamp;
  const video = videoSegments(events).at(-1);
  return last !== undefined && video
    ? Math.max(last, video.at + video.duration)
    : last;
}

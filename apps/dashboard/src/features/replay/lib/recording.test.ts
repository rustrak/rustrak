import { describe, expect, it } from 'vitest';
import { recordingEnd, replayEvents, videoSegments } from './recording';

const T = 1_797_016_016_000;

describe('replayEvents', () => {
  it('joins the segments into one list in time order', () => {
    const at = 1_797_016_145_000;
    const events = replayEvents([
      [
        { type: 4, timestamp: at + 1 },
        { type: 2, timestamp: at + 3 },
      ],
      [{ type: 3, timestamp: at + 2 }],
    ]);
    expect(events.map((e) => e.timestamp - at)).toEqual([1, 2, 3]);
  });

  it('reads a timestamp in seconds as the SDK writes its spans', () => {
    const events = replayEvents([
      [
        { type: 2, timestamp: 1_797_016_145_000 },
        { type: 5, timestamp: 1_797_016_145.75 },
      ],
    ]);
    expect(events.map((e) => e.timestamp)).toEqual([
      1_797_016_145_000, 1_797_016_145_750,
    ]);
  });

  it('moves a recording whose device had its clock wrong', () => {
    const DAY = 86_400_000;
    const segments = [
      [
        { type: 4, timestamp: T },
        { type: 3, timestamp: T + 2_000 },
      ],
    ];
    const at = (started: number) =>
      replayEvents(segments, {
        started_at: new Date(started).toISOString(),
      }).map((e) => e.timestamp);
    // The server corrected the replay's own dates, and its errors', by 2 days.
    expect(at(T + 2 * DAY)).toEqual([T + 2 * DAY, T + 2 * DAY + 2_000]);
    expect(at(T - 2 * DAY)).toEqual([T - 2 * DAY, T - 2 * DAY + 2_000]);
    // A recording that starts a while after its session is not wrong.
    expect(at(T - 600_000)).toEqual([T, T + 2_000]);
  });

  it('drops what is not an rrweb event', () => {
    expect(replayEvents([[null, 'x', { type: 3 }, { timestamp: 1 }]])).toEqual(
      [],
    );
  });
});

// The video of a segment, as the Android and iOS SDKs announce it.
const video = (timestamp: number, payload: object) => ({
  type: 5,
  timestamp,
  data: { tag: 'video', payload },
});

describe('videoSegments', () => {
  it('reads the videos of a mobile replay, in order', () => {
    const events = replayEvents([
      [
        video(T + 5_000, {
          segmentId: 1,
          duration: 4_000,
          width: 4,
          height: 8,
        }),
      ],
      [video(T, { segmentId: 0, duration: 5_000, width: 4, height: 8 })],
    ]);
    expect(videoSegments(events)).toEqual([
      { at: T, id: 0, duration: 5_000, width: 4, height: 8 },
      { at: T + 5_000, id: 1, duration: 4_000, width: 4, height: 8 },
    ]);
  });

  it('skips what is not a video that can be shown', () => {
    const events = replayEvents([
      [
        video(T, { segmentId: 'x/../y', duration: 5, width: 4, height: 8 }),
        video(T, { segmentId: 1, duration: 5, width: 0, height: 8 }),
        video(T, { segmentId: 1, width: 4, height: 8 }),
        { type: 4, timestamp: T, data: {} },
      ],
    ]);
    expect(videoSegments(events)).toEqual([]);
  });
});

describe('recordingEnd', () => {
  it('is the last event, or the end of a video that outlasts it', () => {
    expect(recordingEnd([])).toBeUndefined();
    const meta = { type: 4, timestamp: T, data: {} };
    expect(recordingEnd(replayEvents([[meta]]))).toBe(T);
    expect(
      recordingEnd(
        replayEvents([
          [
            meta,
            video(T, { segmentId: 0, duration: 5_000, width: 4, height: 8 }),
          ],
        ]),
      ),
    ).toBe(T + 5_000);
  });

  it('is when the session ended, though nothing was recorded by then', () => {
    const meta = { type: 4, timestamp: T, data: {} };
    const moved = { type: 3, timestamp: T + 500, data: {} };
    const ending = { finished_at: new Date(T + 9_000).toISOString() };
    expect(recordingEnd(replayEvents([[meta, moved]], ending))).toBe(T + 9_000);
    // An end before the last event is not one.
    expect(
      recordingEnd(
        replayEvents([[meta, moved]], {
          finished_at: new Date(T).toISOString(),
        }),
      ),
    ).toBe(T + 500);
    // Nothing to play is still nothing.
    expect(replayEvents([[meta]], ending)).toHaveLength(1);
    expect(replayEvents([], ending)).toEqual([]);
  });
});

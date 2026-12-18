import { describe, expect, it } from 'vitest';
import {
  focusTrack,
  idleRate,
  idleSpans,
  lastBefore,
  pointerTrack,
} from './track';

const move = (timestamp: number, offsets: number[], source = 1) => ({
  type: 3,
  timestamp,
  data: {
    source,
    positions: offsets.map((timeOffset, i) => ({
      x: i,
      y: i,
      id: 9,
      timeOffset,
    })),
  },
});
const click = (timestamp: number, type = 2) => ({
  type: 3,
  timestamp,
  data: { source: 2, type, id: 9, x: 5, y: 6 },
});

describe('pointerTrack', () => {
  it('places every position at the moment it was taken, not at its batch', () => {
    const track = pointerTrack([move(1000, [-400, -100])]);
    expect(track.map((p) => p.at)).toEqual([600, 900]);
  });

  it('marks a click, and a finger as gone once it is lifted', () => {
    const track = pointerTrack([click(1000), click(2000, 7), click(2100, 9)]);
    expect(track.map((p) => [p.at, p.click, p.touch, p.gone])).toEqual([
      [1000, true, false, false],
      [2000, true, true, false],
      [2100, false, true, true],
    ]);
  });
});

describe('pointerTrack of a broken batch', () => {
  it('skips the positions that say nothing and keeps the rest', () => {
    const batch = move(1000, [-100]);
    batch.data.positions.unshift(
      null as never,
      {} as never,
      { x: 1, y: 1, id: 9 } as never,
    );
    expect(pointerTrack([batch]).map((p) => p.at)).toEqual([900]);
  });
});

describe('focusTrack', () => {
  it('is what had the focus from each moment on, if anything did', () => {
    const track = focusTrack([
      click(1000, 5),
      click(1500),
      click(2000, 6),
      move(2500, [0]),
    ]);
    expect(track).toEqual([
      { at: 1000, id: 9 },
      { at: 2000, id: undefined },
    ]);
  });
});

describe('lastBefore', () => {
  it('finds the last one at or before a moment', () => {
    const track = [{ at: 1 }, { at: 3 }, { at: 3 }, { at: 7 }];
    expect(lastBefore(track, 0)).toBe(-1);
    expect(lastBefore(track, 3)).toBe(2);
    expect(lastBefore(track, 99)).toBe(3);
  });
});

describe('idle time', () => {
  // A page that keeps changing on its own is still idle: nobody touches it.
  const events = [
    { type: 2, timestamp: 0, data: {} },
    click(1_000),
    { type: 3, timestamp: 20_000, data: { source: 0 } },
    click(61_000),
    click(65_000),
  ];

  it('is a gap of over ten seconds between two things the user did', () => {
    expect(idleSpans(events)).toEqual([{ from: 1_000, to: 61_000 }]);
  });

  it('passes in about five seconds, and never slower than the chosen speed', () => {
    const spans = idleSpans(events);
    expect(idleRate(spans, 30_000, 1)).toBe(12);
    expect(idleRate(spans, 30_000, 16)).toBe(16);
    expect(idleRate(spans, 62_000, 2)).toBe(2);
  });
});

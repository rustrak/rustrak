import type { RecordedEvent } from '@/features/replay/lib/recording';
import { EVENT, INTERACTION, SOURCE } from './format';

/** Where the pointer was at a moment, in the window it moved in. */
export interface Pointer {
  at: number;
  x: number;
  y: number;
  /** The node under it, whose frame `x` and `y` are relative to. */
  id: number;
  touch: boolean;
  click: boolean;
  /** A finger lifted from the screen. */
  gone: boolean;
}

interface PointerData {
  source: number;
  type?: number;
  id?: number;
  x?: number;
  y?: number;
  pointerType?: number;
  positions?: { x: number; y: number; id: number; timeOffset: number }[];
}

const MOVES: number[] = [SOURCE.mouseMove, SOURCE.touchMove, SOURCE.drag];
const TOUCH_POINTER = 2;

/**
 * Every place the pointer was, in time order. Moves are recorded in batches,
 * each position saying how long before its batch it was taken.
 */
export function pointerTrack(events: RecordedEvent[]): Pointer[] {
  return events
    .flatMap((event) => {
      const data = event.data as PointerData | undefined;
      if (event.type !== EVENT.incremental || !data) return [];
      if (MOVES.includes(data.source)) return moves(data, event.timestamp);
      return data.source === SOURCE.mouseInteraction
        ? interaction(data, event.timestamp)
        : [];
    })
    .sort((a, b) => a.at - b.at);
}

function moves({ source, positions }: PointerData, batchAt: number): Pointer[] {
  if (!Array.isArray(positions)) return [];
  const touch = source === SOURCE.touchMove;
  // One that does not say where or when is skipped.
  return positions
    .filter((p) => [p?.x, p?.y, p?.timeOffset].every(Number.isFinite))
    .map(({ x, y, id, timeOffset }) => ({
      at: batchAt + timeOffset,
      x,
      y,
      id,
      touch,
      click: false,
      gone: false,
    }));
}

function interaction(
  { type, id, x, y, pointerType }: PointerData,
  at: number,
): Pointer[] {
  // Focus and blur happen nowhere in particular.
  if (x === undefined || y === undefined || id === undefined) return [];
  const pressed = type === INTERACTION.touchStart;
  const gone =
    type === INTERACTION.touchEnd || type === INTERACTION.touchCancel;
  return [
    {
      at,
      x,
      y,
      id,
      touch: pressed || gone || pointerType === TOUCH_POINTER,
      click: pressed || type === INTERACTION.click,
      gone,
    },
  ];
}

/** What had the focus from a moment on; nothing, when it was lost. */
export interface Focus {
  at: number;
  id?: number;
}

/**
 * Where the focus was all along. Read from the whole recording, as the pointer
 * is, because a snapshot does not say what had it.
 */
export function focusTrack(events: RecordedEvent[]): Focus[] {
  return events.flatMap(({ type, timestamp: at, data }) => {
    const { source, type: what, id } = (data ?? {}) as PointerData;
    if (type !== EVENT.incremental || source !== SOURCE.mouseInteraction) {
      return [];
    }
    if (what === INTERACTION.focus) return [{ at, id }];
    return what === INTERACTION.blur ? [{ at, id: undefined }] : [];
  });
}

/** The index of the last one at or before a moment, -1 when all are later. */
export function lastBefore(sorted: { at: number }[], at: number): number {
  let low = 0;
  let high = sorted.length;
  while (low < high) {
    const middle = (low + high) >> 1;
    if ((sorted[middle]?.at ?? 0) <= at) low = middle + 1;
    else high = middle;
  }
  return low - 1;
}

export interface Span {
  from: number;
  to: number;
}

/** Nothing done for longer than this is worth skipping. */
const IDLE_MS = 10_000;
/** How long an idle stretch takes to pass, however long it was. */
const IDLE_PASSES_IN_MS = 5_000;

/** The stretches in which the user did nothing, whatever the page did. */
export function idleSpans(events: RecordedEvent[]): Span[] {
  const spans: Span[] = [];
  let last: number | undefined;
  for (const event of events) {
    const source = (event.data as { source?: number } | undefined)?.source;
    const byUser =
      event.type === EVENT.incremental &&
      source !== undefined &&
      ((source > SOURCE.mutation && source <= SOURCE.touchMove) ||
        source === SOURCE.drag);
    if (!byUser) continue;
    if (last !== undefined && event.timestamp - last > IDLE_MS) {
      spans.push({ from: last, to: event.timestamp });
    }
    last = event.timestamp;
  }
  return spans;
}

/** How fast to play at a moment: the chosen speed, or faster when idle. */
export function idleRate(spans: Span[], at: number, speed: number): number {
  const span = spans.find((s) => at >= s.from && at < s.to);
  if (!span) return speed;
  return Math.max(speed, (span.to - span.from) / IDLE_PASSES_IN_MS);
}

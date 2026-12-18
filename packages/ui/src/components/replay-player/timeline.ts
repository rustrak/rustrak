import type { IconComponent } from '../icon/icon';

/*
 * The player's arithmetic, apart from React. Every moment is in milliseconds
 * from the start of the session.
 */

/** Something that happened, worth a place on the timeline. */
export interface ReplayMark {
  id: string;
  at: number;
  /** What kind of thing it was: `Click`, `POST 500`, `TypeError`. */
  label?: string;
  /** Which one: the element, the address, the message. */
  detail?: string;
  icon: IconComponent;
  /** Only what went wrong has one; the rest stays grey. */
  tone?: ReplayMarkTone;
}

export type ReplayMarkTone = 'error' | 'warning';

/** A page or a screen, from the moment it was opened. */
export interface ReplayPage {
  at: number;
  url: string;
}

export interface ReplaySpan {
  from: number;
  to: number;
}

export interface MarkCluster<T> {
  /** Where its first mark is, in the units `position` answers in. */
  x: number;
  marks: T[];
}

/**
 * Marks closer than `gap` to the first of a group are drawn as one: two dots
 * on top of each other can be neither told apart nor clicked. Measured from
 * the first and not from the last, so a busy stretch does not chain into a
 * single mark as long as the timeline.
 */
export function clusterMarks<T extends { at: number }>(
  marks: readonly T[],
  position: (at: number) => number,
  gap: number,
): MarkCluster<T>[] {
  const clusters: MarkCluster<T>[] = [];
  for (const mark of marks) {
    const x = position(mark.at);
    const last = clusters.at(-1);
    if (last && x - last.x < gap) last.marks.push(mark);
    else clusters.push({ x, marks: [mark] });
  }
  return clusters;
}

/** Worst first: a cluster that holds an error reads as an error. */
export function clusterTone(
  marks: readonly Pick<ReplayMark, 'tone'>[],
): ReplayMarkTone | undefined {
  const tones = marks.map((mark) => mark.tone);
  if (tones.includes('error')) return 'error';
  return tones.includes('warning') ? 'warning' : undefined;
}

/** The stretch each page was open for; one for all of it when none is known. */
export function pageSpans(
  pages: readonly ReplayPage[],
  total: number,
): ReplaySpan[] {
  if (pages.length === 0) return [{ from: 0, to: total }];
  return pages.map((page, i) => ({
    from: page.at,
    to: pages[i + 1]?.at ?? total,
  }));
}

/** The index of the page open at a moment; the first one before any. */
export function pageAt(pages: readonly ReplayPage[], at: number): number {
  const next = pages.findIndex((page) => page.at > at);
  return Math.max(0, (next === -1 ? pages.length : next) - 1);
}

/** Seconds as a player shows them: `1:05`, or `1:02:05` past an hour. */
export function formatClock(seconds: number): string {
  const total = Math.floor(seconds);
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = String(total % 60).padStart(2, '0');
  return h > 0 ? `${h}:${String(m).padStart(2, '0')}:${s}` : `${m}:${s}`;
}

/** A URL without its origin; a screen's name as it is. */
export function urlPath(url: string): string {
  try {
    const { pathname, search, hash } = new URL(url);
    return pathname + search + hash;
  } catch {
    return url;
  }
}

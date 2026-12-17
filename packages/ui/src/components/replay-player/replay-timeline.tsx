import {
  type FocusEvent,
  type KeyboardEvent,
  type PointerEvent,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import { focusRing } from '../../lib/focus';
import { interactiveTransition } from '../../lib/motion';
import { tv } from '../../lib/tv';
import { Popover } from '../popover/popover';
import type { ReplayPlayerLabels } from './labels';
import {
  clusterMarks,
  clusterTone,
  formatClock,
  type MarkCluster,
  pageAt,
  pageSpans,
  type ReplayMark,
  type ReplayPage,
  type ReplaySpan,
  urlPath,
} from './timeline';

/** Marks closer than this many pixels are drawn as one. */
const MARK_GAP = 12;
/** How many of a mark's events its card names before counting the rest. */
const CARD_MARKS = 4;
/** The slider moves by tenths of a second. */
const STEP_MS = 100;
/** What separates a page's piece of the rail from the next. */
const PAGE_GAP = 3;

/** Cut out of the rail where nobody did anything. */
const IDLE_FILL =
  'repeating-linear-gradient(135deg, var(--surface-panel) 0 1px, transparent 1px 5px)';

const timeline = tv({
  slots: {
    root: 'relative h-9 select-none',
    rail: 'pointer-events-none absolute inset-x-0 bottom-2 h-1',
    piece: 'absolute inset-y-0 min-w-px rounded-2xs bg-border-strong',
    idle: 'absolute inset-y-0',
    played: 'absolute inset-y-0 overflow-hidden rounded-2xs',
    playedFill: 'absolute inset-y-0 left-0 bg-surface-brand',
    /*
     * The control itself: unseen, over the rail and the lane above it, so a
     * press anywhere on the timeline is a press on it. Its thumb has no width,
     * or the browser would shift the value to keep one inside the track.
     */
    range: [
      'peer absolute inset-0 m-0 size-full cursor-pointer appearance-none opacity-0',
      '[&::-webkit-slider-thumb]:w-px [&::-webkit-slider-thumb]:appearance-none',
      '[&::-moz-range-thumb]:w-px [&::-moz-range-thumb]:border-0',
    ],
    /* Zero width and centred, rather than moved back by half its own. */
    playhead: [
      'pointer-events-none absolute bottom-1 -ml-1.5 size-3 rounded-full',
      'border-2 border-panel bg-fg',
      'peer-focus-visible:ring-2 peer-focus-visible:ring-ring',
    ],
    pointer:
      'pointer-events-none absolute top-0 bottom-1 w-px bg-border-strong',
    mark: [
      'group/mark absolute top-0 -ml-1.5 flex h-5 w-3 cursor-pointer',
      'items-center justify-center rounded-2xs',
      focusRing,
    ],
    dot: [
      'h-2 rounded-full bg-fg-subtle',
      'group-hover/mark:scale-150 motion-reduce:group-hover/mark:scale-100',
      interactiveTransition,
    ],
    card: [
      'pointer-events-none absolute bottom-full z-20 mb-1 flex w-64 max-w-full flex-col',
      'rounded-md border border-border-tooltip bg-surface-tooltip px-2.5 py-2',
      'text-fg-on-tooltip text-meta shadow-tooltip',
    ],
    cardHead: 'flex items-baseline gap-2',
    cardTime: 'font-mono text-mono tabular-nums',
    cardPage: 'min-w-0 truncate',
    cardLine: 'mt-1.5 flex items-center gap-1.5',
    option: [
      'flex h-control-md w-full items-center gap-2 rounded-sm px-2',
      'text-left text-meta hover:bg-surface-hover',
      interactiveTransition,
      focusRing,
    ],
    optionTime:
      'ml-auto shrink-0 pl-2 font-mono text-fg-subtle text-mono-sm tabular-nums',
    icon: 'shrink-0 text-fg-ghost',
    label: 'shrink-0 font-medium text-fg-secondary',
    detail: 'min-w-0 truncate font-mono text-fg-subtle text-mono-sm',
  },
  variants: {
    tone: {
      error: { dot: 'h-2.5 bg-sev-error', icon: 'text-sev-error-fg' },
      warning: { dot: 'h-2.5 bg-sev-warning', icon: 'text-sev-warning-fg' },
    },
    several: { true: { dot: 'w-2' }, false: { dot: 'w-1' } },
    /* The card is dark in both themes: its text and icons keep to it. */
    onCard: { true: { label: 'text-inherit', detail: 'text-inherit' } },
  },
  compoundVariants: [
    { onCard: true, tone: 'error', class: { icon: 'text-sev-error' } },
    { onCard: true, tone: 'warning', class: { icon: 'text-sev-warning' } },
  ],
});

const styles = timeline();

export interface ReplayTimelineProps {
  time: number;
  total: number;
  pages: readonly ReplayPage[];
  marks: readonly ReplayMark[];
  idle: readonly ReplaySpan[];
  labels: ReplayPlayerLabels;
  onSeek: (at: number) => void;
  onSelectMark: (mark: ReplayMark) => void;
}

/**
 * The timeline: a rail cut where the user changed page and hatched where they
 * did nothing, and above it a mark for everything worth going to.
 *
 * Pointing at it says what was going on then. A mark is a button that goes to
 * its moment; marks on top of each other are one, which asks which.
 */
export function ReplayTimeline({
  time,
  total,
  pages,
  marks,
  idle,
  labels,
  onSeek,
  onSelectMark,
}: ReplayTimelineProps) {
  const [track, width] = useWidth();
  // Where the pointer or the focus is, in pixels, and the mark under it.
  const [pointed, setPointed] = useState<{ x: number; cluster?: number }>();
  // By its first mark: the marks group anew when the timeline is resized.
  const [opened, setOpened] = useState<string>();
  // The one mark Tab reaches; the arrows move it along.
  const [stop, setStop] = useState(0);

  const clusters = useMemo(() => {
    if (!width || total <= 0) return [];
    const position = (at: number) =>
      Math.min(1, Math.max(0, at / total)) * width;
    return clusterMarks(marks, position, MARK_GAP);
  }, [marks, total, width]);
  const cluster =
    pointed?.cluster === undefined ? undefined : clusters[pointed.cluster];

  const onPointerMove = (event: PointerEvent<HTMLDivElement>) => {
    const box = event.currentTarget.getBoundingClientRect();
    setPointed({
      x: Math.min(box.width, Math.max(0, event.clientX - box.left)),
      cluster: markIndex(event.target),
    });
  };

  const onMarkFocus = (event: FocusEvent<HTMLElement>) => {
    const index = markIndex(event.target);
    const focused = index === undefined ? undefined : clusters[index];
    if (!focused || !event.target.matches(':focus-visible')) return;
    setPointed({ x: focused.x, cluster: index });
  };

  // Only once the keyboard is what got here: after a click, the arrows are
  // still the player's.
  const onMarkKeys = (event: KeyboardEvent<HTMLElement>) => {
    const index = markIndex(event.target);
    if (index === undefined) return;
    if (!(event.target as Element).matches(':focus-visible')) return;
    const last = clusters.length - 1;
    const next = {
      ArrowLeft: Math.max(0, index - 1),
      ArrowRight: Math.min(last, index + 1),
      Home: 0,
      End: last,
    }[event.key];
    if (next === undefined) return;
    event.preventDefault();
    setStop(next);
    event.currentTarget
      .querySelector<HTMLElement>(`[data-mark="${next}"]`)
      ?.focus();
  };

  return (
    <div
      ref={track}
      className={styles.root()}
      onPointerMove={onPointerMove}
      onPointerLeave={() => setPointed(undefined)}
    >
      <Rail time={time} total={total} pages={pages} idle={idle} />
      <input
        type="range"
        className={styles.range()}
        min={0}
        // A whole number of steps, or the last moments are out of reach.
        max={Math.ceil(total / STEP_MS) * STEP_MS}
        step={STEP_MS}
        value={Math.min(time, total)}
        aria-label={labels.position}
        aria-valuetext={`${formatClock(time / 1000)} / ${formatClock(total / 1000)}`}
        onChange={(event) =>
          onSeek(Math.min(Number(event.target.value), total))
        }
      />
      <span
        className={styles.playhead()}
        style={{ left: `${percent(time, total)}%` }}
      />
      {pointed ? (
        <span
          className={styles.pointer()}
          style={{ left: cluster?.x ?? pointed.x }}
        />
      ) : null}

      {clusters.length > 0 ? (
        // biome-ignore lint/a11y/useSemanticElements: a fieldset is a form's.
        <div
          role="group"
          aria-label={labels.marks}
          onFocus={onMarkFocus}
          onBlur={() => setPointed(undefined)}
          onKeyDown={onMarkKeys}
        >
          {clusters.map((own, i) => (
            <Mark
              key={own.marks[0]?.id}
              index={i}
              cluster={own}
              labels={labels}
              // A narrower timeline may have fewer marks than it had.
              tabStop={i === Math.min(stop, clusters.length - 1)}
              open={opened !== undefined && opened === own.marks[0]?.id}
              onOpenChange={(open) =>
                setOpened(open ? own.marks[0]?.id : undefined)
              }
              onSelect={(mark) => {
                setOpened(undefined);
                setPointed(undefined);
                onSelectMark(mark);
              }}
            />
          ))}
        </div>
      ) : null}

      {pointed && opened === undefined && width > 0 ? (
        <Card
          x={cluster?.x ?? pointed.x}
          at={cluster?.marks[0]?.at ?? (pointed.x / width) * total}
          pages={pages}
          marks={cluster?.marks ?? []}
          labels={labels}
        />
      ) : null}
    </div>
  );
}

function percent(at: number, total: number): number {
  return total > 0 ? Math.min(100, Math.max(0, (at / total) * 100)) : 0;
}

/** Which mark an event happened on, if on any. */
function markIndex(target: EventTarget): number | undefined {
  const mark =
    target instanceof Element
      ? target.closest<HTMLElement>('[data-mark]')
      : null;
  return mark ? Number(mark.dataset.mark) : undefined;
}

/** A box and how wide it is, measured before it paints. */
function useWidth() {
  const box = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(0);
  useLayoutEffect(() => {
    const element = box.current;
    if (!element) return;
    const measure = () => setWidth(element.clientWidth);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, []);
  return [box, width] as const;
}

/** What is left, hatched where it is quiet, and over it what has played. */
function Rail({
  time,
  total,
  pages,
  idle,
}: Pick<ReplayTimelineProps, 'time' | 'total' | 'pages' | 'idle'>) {
  const pieces = pageSpans(pages, total).map(({ from, to }) => ({
    from,
    played: Math.min(1, (time - from) / Math.max(1, to - from)),
    style: {
      left: `${percent(from, total)}%`,
      width: `calc(${percent(to, total) - percent(from, total)}% - ${to < total ? PAGE_GAP : 0}px)`,
    },
  }));
  return (
    <div className={styles.rail()}>
      {pieces.map((piece) => (
        <span key={piece.from} className={styles.piece()} style={piece.style} />
      ))}
      {idle.map(({ from, to }) => (
        <span
          key={from}
          className={styles.idle()}
          style={{
            left: `${percent(from, total)}%`,
            width: `${percent(to, total) - percent(from, total)}%`,
            backgroundImage: IDLE_FILL,
          }}
        />
      ))}
      {pieces
        .filter((piece) => piece.played > 0)
        .map((piece) => (
          <span
            key={piece.from}
            className={styles.played()}
            style={piece.style}
          >
            <span
              className={styles.playedFill()}
              style={{ width: `${piece.played * 100}%` }}
            />
          </span>
        ))}
    </div>
  );
}

/** One moment, or several too close to tell apart. */
function Mark({
  index,
  cluster: { marks, x },
  labels,
  tabStop,
  open,
  onOpenChange,
  onSelect,
}: {
  index: number;
  cluster: MarkCluster<ReplayMark>;
  labels: ReplayPlayerLabels;
  tabStop: boolean;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onSelect: (mark: ReplayMark) => void;
}) {
  const [only, ...rest] = marks;
  if (!only) return null;
  const several = rest.length > 0;
  const button = (
    <button
      type="button"
      tabIndex={tabStop ? 0 : -1}
      data-mark={index}
      aria-label={
        several
          ? labels.events(marks.length)
          : [only.label, only.detail].filter(Boolean).join(': ') ||
            formatClock(only.at / 1000)
      }
      className={styles.mark()}
      style={{ left: x }}
      onClick={several ? undefined : () => onSelect(only)}
    >
      <span className={styles.dot({ tone: clusterTone(marks), several })} />
    </button>
  );
  if (!several) return button;
  return (
    <Popover
      side="top"
      align="center"
      open={open}
      onOpenChange={onOpenChange}
      trigger={button}
      title={labels.events(marks.length)}
      popupClassName="max-h-72 w-80"
    >
      <ul className="p-1.5">
        {marks.map((mark) => (
          <li key={mark.id}>
            <button
              type="button"
              className={styles.option()}
              onClick={() => onSelect(mark)}
            >
              <MarkLine mark={mark} />
              <span className={styles.optionTime()}>
                {formatClock(Math.max(0, mark.at) / 1000)}
              </span>
            </button>
          </li>
        ))}
      </ul>
    </Popover>
  );
}

/** What was going on at the moment pointed at. */
function Card({
  x,
  at,
  pages,
  marks,
  labels,
}: {
  x: number;
  at: number;
  pages: readonly ReplayPage[];
  marks: readonly ReplayMark[];
  labels: ReplayPlayerLabels;
}) {
  return (
    <div
      className={styles.card()}
      // Centred on the moment, without leaving the timeline at either end: the
      // card is 16rem wide, whatever the browser's font makes of it.
      style={{ left: `clamp(0px, ${x}px - 8rem, 100% - 16rem)` }}
    >
      <span className={styles.cardHead()}>
        <span className={styles.cardTime()}>
          {formatClock(Math.max(0, at) / 1000)}
        </span>
        <span className={styles.cardPage()}>
          {urlPath(pages[pageAt(pages, at)]?.url ?? '')}
        </span>
      </span>
      {marks.slice(0, CARD_MARKS).map((mark) => (
        <span key={mark.id} className={styles.cardLine()}>
          <MarkLine mark={mark} onCard />
        </span>
      ))}
      {marks.length > CARD_MARKS ? (
        <span className={styles.cardLine()}>
          {labels.more(marks.length - CARD_MARKS)}
        </span>
      ) : null}
    </div>
  );
}

function MarkLine({ mark, onCard }: { mark: ReplayMark; onCard?: boolean }) {
  return (
    <>
      <mark.icon
        size="lg"
        className={styles.icon({ tone: mark.tone, onCard })}
      />
      {mark.label ? (
        <span className={styles.label({ onCard })}>{mark.label}</span>
      ) : null}
      <span className={styles.detail({ onCard })}>{mark.detail}</span>
    </>
  );
}

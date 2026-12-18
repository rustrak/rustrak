import { type ReactNode, useRef } from 'react';
import { cn } from '../../lib/cn';
import { focusRingInset } from '../../lib/focus';
import { interactiveTransition, pressScaleTrigger } from '../../lib/motion';
import { tv } from '../../lib/tv';
import { Button } from '../button/button';
import type { IconComponent } from '../icon/icon';
import {
  Back10Icon,
  ExitFullscreenIcon,
  Forward10Icon,
  FullscreenIcon,
  NetworkIcon,
  PauseIcon,
  PlayIcon,
} from '../icon/icon-catalog';
import { Menu } from '../menu/menu';
import { Separator } from '../separator/separator';
import { Switch } from '../switch/switch';
import { Tooltip } from '../tooltip/tooltip';
import { ENGLISH_LABELS, type ReplayPlayerLabels } from './labels';
import { ReplayTimeline } from './replay-timeline';
import {
  formatClock,
  pageAt,
  type ReplayMark,
  type ReplayPage,
  type ReplaySpan,
  urlPath,
} from './timeline';
import { useFullScreen } from './use-full-screen';
import { usePlayerKeys } from './use-player-keys';

const SPEEDS = [0.5, 1, 2, 4, 8];
const JUMP_MS = 10_000;
/** Module constants, so leaving a list out does not look like a new one. */
const NO_PAGES: ReplayPage[] = [];
const NO_MARKS: ReplayMark[] = [];
const NO_SPANS: ReplaySpan[] = [];

/**
 * A recorded session, played: the page the user was on, what they saw, and
 * under it the timeline over one row of controls.
 *
 * It draws the player and not the session. What plays comes in as `children`,
 * and whoever plays it owns the clock: the player is told where the playhead
 * is and asks for it to be moved. That is what lets a rebuilt web page, a
 * phone's video and a story in Storybook share the same controls.
 */
const player = tv({
  slots: {
    root: 'flex min-h-0 min-w-0 flex-col bg-panel',
    address: [
      'flex h-10 w-full shrink-0 items-center justify-start gap-2',
      'border-border-divider border-b px-4',
      'text-left font-mono text-fg-secondary text-mono',
    ],
    addressMenu: [
      'cursor-pointer hover:bg-surface-hover',
      interactiveTransition,
      pressScaleTrigger,
      focusRingInset,
    ],
    stage: 'group/stage relative min-h-56 flex-1 overflow-hidden bg-canvas',
    picture: 'absolute inset-0',
    playOnPicture:
      'absolute inset-0 flex cursor-pointer items-center justify-center',
    playBadge: [
      'flex size-14 items-center justify-center rounded-full',
      'bg-scrim text-white opacity-0 group-hover/stage:opacity-100',
      interactiveTransition,
    ],
    /* `@container`: the row answers to the player's width, not the window's. */
    footer:
      '@container shrink-0 border-border-divider border-t px-4 pt-2 pb-2.5',
    controls: 'mt-1 flex items-center gap-1 @max-md:gap-0',
    jumps: 'flex items-center gap-1 @max-md:gap-0 @max-xs:hidden',
    clock: [
      'shrink-0 whitespace-nowrap px-2 @max-md:px-1',
      'font-mono text-fg-secondary text-mono tabular-nums',
    ],
    skip: 'flex min-w-0 items-center gap-2 text-fg-subtle text-meta',
    end: 'ml-auto flex shrink-0 items-center gap-1 @max-md:gap-0',
  },
});

const styles = player();

/** Over the caller's own size, whatever breakpoint it was given at. */
const FULL = [
  'fixed inset-0 z-40 rounded-none border-0',
  'h-dvh! max-h-none! w-auto! max-w-none!',
];

export interface ReplayPlayerProps {
  /** What plays. It is given the whole stage. */
  children: ReactNode;
  playing: boolean;
  /** Where the playhead is. Every moment is in milliseconds from the start. */
  time: number;
  /** How long the session runs. */
  total: number;
  /** How many times faster than it happened: `1`, `2`, `0.5`. */
  speed: number;
  /** Plays, or pauses what is playing. */
  onToggle: () => void;
  onSeek: (at: number) => void;
  onSpeedChange: (speed: number) => void;
  /** Left out, the session has no quiet stretches and the switch is not drawn. */
  skipInactive?: boolean;
  onSkipInactiveChange?: (skip: boolean) => void;
  /** The pages gone through, in order. Each is a piece of the timeline. */
  pages?: readonly ReplayPage[];
  /** What happened, in order. Keep the same array while it has not changed. */
  marks?: readonly ReplayMark[];
  /** The stretches nobody did anything in. */
  idle?: readonly ReplaySpan[];
  /** A mark was picked. The player has already asked to go to its moment. */
  onSelectMark?: (mark: ReplayMark) => void;
  /** The keys work anywhere on the page, not only while the focus is here. */
  shortcuts?: boolean;
  /** Beside the full screen button. */
  actions?: ReactNode;
  /** Whatever is left out stays English. */
  labels?: Partial<ReplayPlayerLabels>;
  /** Its height, above all: the stage takes what the controls leave. */
  className?: string;
}

export function ReplayPlayer({
  children,
  playing,
  time,
  total,
  speed,
  onToggle,
  onSeek,
  onSpeedChange,
  skipInactive,
  onSkipInactiveChange,
  pages = NO_PAGES,
  marks = NO_MARKS,
  idle = NO_SPANS,
  onSelectMark,
  shortcuts = false,
  actions,
  labels: given,
  className,
}: ReplayPlayerProps) {
  const root = useRef<HTMLDivElement>(null);
  const [full, setFull] = useFullScreen();
  const labels = { ...ENGLISH_LABELS, ...given };
  const seek = (at: number) => onSeek(Math.min(total, Math.max(0, at)));
  const back = () => seek(time - JUMP_MS);
  const forward = () => seek(time + JUMP_MS);

  usePlayerKeys(root, shortcuts || full, {
    ' ': onToggle,
    ArrowLeft: back,
    ArrowRight: forward,
    Escape: () => full && setFull(false),
  });

  return (
    <div
      ref={root}
      data-slot="replay-player"
      className={cn(styles.root({ className }), full && FULL)}
    >
      <Address pages={pages} time={time} label={labels.pages} onSeek={seek} />
      <div className={styles.stage()}>
        <div className={styles.picture()}>{children}</div>
        {/* A click on the picture plays or pauses, as in any player. The
            controls below hold the same button for the keyboard. */}
        <button
          type="button"
          tabIndex={-1}
          aria-hidden="true"
          className={styles.playOnPicture()}
          onClick={onToggle}
        >
          {playing ? null : (
            <span className={styles.playBadge()}>
              <PlayIcon size="3xl" />
            </span>
          )}
        </button>
      </div>

      <div className={styles.footer()}>
        <ReplayTimeline
          time={time}
          total={total}
          pages={pages}
          marks={marks}
          idle={idle}
          labels={labels}
          onSeek={seek}
          onSelectMark={(mark) => {
            seek(mark.at);
            onSelectMark?.(mark);
          }}
        />
        <div className={styles.controls()}>
          <Control
            variant="secondary"
            icon={playing ? PauseIcon : PlayIcon}
            label={playing ? labels.pause : labels.play}
            onClick={onToggle}
          />
          {/* The first to go: on a phone the timeline is under the thumb. */}
          <div className={styles.jumps()}>
            <Control icon={Back10Icon} label={labels.back} onClick={back} />
            <Control
              icon={Forward10Icon}
              label={labels.forward}
              onClick={forward}
            />
          </div>
          <span className={styles.clock()}>
            {formatClock(time / 1000)} / {formatClock(total / 1000)}
          </span>
          <Menu
            side="top"
            trigger={
              <Button size="sm" variant="ghost" menu aria-label={labels.speed}>
                {speed}×
              </Button>
            }
            actions={SPEEDS.map((option) => ({
              id: String(option),
              label: `${option}×`,
              selected: option === speed,
              onSelect: () => onSpeedChange(option),
            }))}
          />
          {skipInactive === undefined ? null : (
            <>
              <Separator
                orientation="vertical"
                className="mx-2 h-4 @max-md:hidden"
              />
              <label className={styles.skip()}>
                <Switch
                  checked={skipInactive}
                  onCheckedChange={onSkipInactiveChange}
                />
                <span className="truncate @max-md:sr-only">
                  {labels.skipInactive}
                </span>
              </label>
            </>
          )}
          <div className={styles.end()}>
            {actions}
            <Control
              icon={full ? ExitFullscreenIcon : FullscreenIcon}
              label={full ? labels.exitFullScreen : labels.fullScreen}
              onClick={() => setFull(!full)}
            />
          </div>
        </div>
      </div>
    </div>
  );
}

ReplayPlayer.displayName = 'ReplayPlayer';

/** A control that is only an icon, named when pointed at. */
function Control({
  icon,
  label,
  variant = 'ghost',
  onClick,
}: {
  icon: IconComponent;
  label: string;
  variant?: 'secondary' | 'ghost';
  onClick: () => void;
}) {
  return (
    <Tooltip content={label}>
      <Button
        size="sm"
        variant={variant}
        icon={icon}
        aria-label={label}
        onClick={onClick}
      />
    </Tooltip>
  );
}

/** Where the user was; past one page, a menu of all of them. */
function Address({
  pages,
  time,
  label,
  onSeek,
}: {
  pages: readonly ReplayPage[];
  time: number;
  label: string;
  onSeek: (at: number) => void;
}) {
  const current = pageAt(pages, time);
  const url = pages[current]?.url || '–';
  const address = (
    <>
      <NetworkIcon size="lg" className="shrink-0 text-fg-ghost" />
      <span className="min-w-0 truncate" title={url}>
        {url}
      </span>
    </>
  );
  if (pages.length < 2) {
    return <div className={styles.address()}>{address}</div>;
  }
  return (
    <Menu
      popupClassName="max-h-96 w-96 max-w-[calc(100vw-2rem)] overflow-y-auto"
      trigger={
        <button
          type="button"
          aria-label={label}
          className={cn(styles.address(), styles.addressMenu())}
        >
          {address}
          <span className="ml-auto shrink-0 text-fg-subtle tabular-nums">
            {current + 1} / {pages.length}
          </span>
        </button>
      }
      actions={pages.map((page, i) => ({
        id: String(i),
        label: urlPath(page.url) || '–',
        shortcut: formatClock(page.at / 1000),
        selected: i === current,
        onSelect: () => onSeek(page.at),
      }))}
    />
  );
}

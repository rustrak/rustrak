import {
  type RecordedEvent,
  recordingEnd,
  videoSegments,
} from '@/features/replay/lib/recording';
import { EVENT, SOURCE } from './format';
import { RecordedPage } from './page';
import {
  type Focus,
  focusTrack,
  idleRate,
  idleSpans,
  lastBefore,
  type Pointer,
  pointerTrack,
  type Span,
} from './track';
import { RecordedScreen } from './video';

export interface ReplayerOptions {
  /** Where it opens, in milliseconds from the start. */
  startAt: number;
  playing: boolean;
  speed: number;
  skipInactive: boolean;
  /** Where the video of a segment is, for a phone's replay. */
  videoUrl: (segmentId: number) => string;
  /** The playhead moved, by itself or because it was asked to. */
  onTime: (time: number) => void;
  onFinish: () => void;
}

/** The longest a frame may count for: a tab in the background gets none. */
const LONGEST_FRAME_MS = 250;
/** How long a click shows around the pointer. */
const CLICK_MS = 300;

const CURSOR = `<svg width="20" height="24" viewBox="0 0 20 24" style="position:absolute;left:-2px;top:-2px"><path d="M2 2v17l4.6-4.2 2.9 6.6 3-1.3-2.9-6.5H16z" fill="#111" stroke="#fff" stroke-width="1.5" stroke-linejoin="round"/></svg>`;

/**
 * Plays a recording made by the Sentry SDK in a box: it keeps the clock, and
 * has the page changed to what it was at the moment the clock shows.
 *
 * Moving forward applies the events in between; moving back starts over from
 * the snapshot before, since a change cannot be undone.
 */
export class Replayer {
  /** When the recording starts, as a Unix time in milliseconds. */
  readonly start: number;
  /** How long it runs, in milliseconds. */
  readonly total: number;
  private time = 0;
  private playing = false;
  private speed: number;
  private skipInactive: boolean;
  /** How many events the page already shows. */
  private applied = 0;
  private shownAt = Number.NEGATIVE_INFINITY;
  private animation = 0;
  private lastFrame = 0;
  private size = { width: 0, height: 0 };
  private readonly snapshots: { at: number; index: number }[];
  private readonly pointers: Pointer[];
  private readonly clicks: Pointer[];
  private readonly focuses: Focus[];
  private readonly idle: Span[];
  private readonly wrapper: HTMLDivElement;
  private readonly cursor: HTMLDivElement;
  private readonly ring: HTMLDivElement;
  private readonly page: RecordedPage | RecordedScreen;
  private readonly observer: ResizeObserver;

  constructor(
    private readonly root: HTMLElement,
    private readonly events: RecordedEvent[],
    private readonly options: ReplayerOptions,
  ) {
    this.start = events[0]?.timestamp ?? 0;
    this.total = (recordingEnd(events) ?? 0) - this.start;
    this.speed = options.speed;
    this.skipInactive = options.skipInactive;
    this.snapshots = events.flatMap((event, index) =>
      event.type === EVENT.snapshot ? [{ at: event.timestamp, index }] : [],
    );
    this.pointers = pointerTrack(events);
    this.clicks = this.pointers.filter((p) => p.click);
    this.focuses = focusTrack(events);

    this.wrapper = root.ownerDocument.createElement('div');
    this.wrapper.style.cssText =
      'position:absolute;transform-origin:top left;overflow:hidden';
    root.append(this.wrapper);
    const resize = (width: number, height: number) => {
      this.size = { width, height };
      this.fit();
    };
    const videos = videoSegments(events);
    this.page = videos.length
      ? new RecordedScreen(this.wrapper, videos, options.videoUrl, resize)
      : new RecordedPage(this.wrapper, resize);
    // A video cannot be hurried through what nobody touched.
    this.idle = videos.length ? [] : idleSpans(events);
    this.cursor = root.ownerDocument.createElement('div');
    this.cursor.style.cssText =
      'position:absolute;left:0;top:0;width:0;height:0;pointer-events:none;visibility:hidden';
    this.cursor.innerHTML = CURSOR;
    this.ring = root.ownerDocument.createElement('div');
    this.ring.style.cssText =
      'position:absolute;left:-18px;top:-18px;width:36px;height:36px;border-radius:50%;background:rgb(80 120 255/.35);border:2px solid rgb(80 120 255)';
    this.cursor.append(this.ring);
    this.wrapper.append(this.cursor);

    this.observer = new ResizeObserver(() => this.fit());
    this.observer.observe(root);
    this.setSpeed(options.speed);
    this.seek(options.startAt);
    if (options.playing) this.play();
  }

  play() {
    if (this.playing) return;
    this.playing = true;
    this.lastFrame = performance.now();
    this.animation = requestAnimationFrame(this.tick);
    this.page.settle(this.start + this.time, true);
  }

  pause() {
    this.playing = false;
    cancelAnimationFrame(this.animation);
    this.page.settle(this.start + this.time, false);
  }

  seek(time: number) {
    this.time = Math.max(0, Math.min(time, this.total));
    this.show();
    this.options.onTime(this.time);
  }

  setSpeed(speed: number) {
    this.speed = speed;
    if (this.page instanceof RecordedScreen) this.page.setSpeed(speed);
  }

  setSkipInactive(skip: boolean) {
    this.skipInactive = skip;
  }

  /** What another player needs to go on from here. */
  state() {
    const { time: startAt, playing, speed, skipInactive } = this;
    return { startAt, playing, speed, skipInactive };
  }

  destroy() {
    cancelAnimationFrame(this.animation);
    this.observer.disconnect();
    if (this.page instanceof RecordedScreen) this.page.destroy();
    this.wrapper.remove();
  }

  private readonly tick = (now: number) => {
    const elapsed = Math.min(
      Math.max(0, now - this.lastFrame),
      LONGEST_FRAME_MS,
    );
    this.lastFrame = now;
    if (this.page instanceof RecordedScreen && !this.page.ready()) {
      // Its video is still loading: time waits for it.
      this.page.settle(this.start + this.time, true);
      this.animation = requestAnimationFrame(this.tick);
      return;
    }
    const rate = this.skipInactive
      ? idleRate(this.idle, this.start + this.time, this.speed)
      : this.speed;
    this.seek(this.time + elapsed * rate);
    if (this.time >= this.total) {
      this.pause();
      this.options.onFinish();
      return;
    }
    this.animation = requestAnimationFrame(this.tick);
  };

  /** Brings the page to the moment the clock shows. */
  private show() {
    const now = this.start + this.time;
    // Before the first snapshot there is nothing to show but that snapshot.
    const from = this.snapshots[Math.max(0, lastBefore(this.snapshots, now))];
    if (from && (from.index >= this.applied || now < this.shownAt)) {
      const snapshot = this.events[from.index];
      const size = this.events.findLast(
        (event, i) => i < from.index && isSize(event),
      );
      if (size) this.page.apply(size);
      if (snapshot) this.page.rebuild(snapshot);
      this.applied = from.index + 1;
      for (
        let event = this.events[this.applied];
        event && endsSnapshot(event, from.at);
        event = this.events[this.applied]
      ) {
        this.page.apply(event);
        this.applied += 1;
      }
    }
    for (
      let event = this.events[this.applied];
      event && event.timestamp <= now;
      event = this.events[this.applied]
    ) {
      this.page.apply(event);
      this.applied += 1;
    }
    this.shownAt = now;
    this.page.settle(now, this.playing);
    this.point(now);
  }

  private point(now: number) {
    const pointer = this.pointers[lastBefore(this.pointers, now)];
    const shown = pointer && !pointer.gone;
    this.page.focus(this.focuses[lastBefore(this.focuses, now)]?.id);
    this.page.hover(shown && !pointer.touch ? pointer.id : undefined);
    this.cursor.style.visibility = shown ? 'visible' : 'hidden';
    if (!shown) return;
    const offset = this.page.offsetOf(pointer.id);
    this.cursor.style.transform = `translate(${pointer.x + offset.x}px,${pointer.y + offset.y}px)`;
    const click = this.clicks[lastBefore(this.clicks, now)];
    const pressed = click !== undefined && now - click.at < CLICK_MS;
    // A finger has no arrow: the ring is all there is to see of it.
    this.ring.style.display = pressed || pointer.touch ? 'block' : 'none';
    (this.cursor.firstElementChild as SVGElement).style.display = pointer.touch
      ? 'none'
      : 'block';
  }

  /** Scales the recorded window to the box, centred. */
  private fit() {
    const { width, height } = this.size;
    if (!width || !height) return;
    const { clientWidth, clientHeight } = this.root;
    const scale = Math.min(clientWidth / width, clientHeight / height);
    const { style } = this.wrapper;
    style.width = `${width}px`;
    style.height = `${height}px`;
    style.transform = `scale(${scale})`;
    style.left = `${(clientWidth - width * scale) / 2}px`;
    style.top = `${(clientHeight - height * scale) / 2}px`;
  }
}

/** How long after a snapshot the recorder is still writing down its parts. */
const SNAPSHOT_MS = 100;

/**
 * The frames and the adopted stylesheets of a page are recorded right after
 * its snapshot: without them, a replay opened on its first moment shows the
 * page unstyled and its frames empty. A frame is part of it whenever it
 * loaded; a stylesheet adopted later is a change like any other.
 */
function endsSnapshot(event: RecordedEvent, snapshotAt: number): boolean {
  const data = event.data as
    | { source?: number; isAttachIframe?: boolean }
    | undefined;
  if (event.type !== EVENT.incremental) return false;
  if (data?.isAttachIframe) return true;
  return (
    data?.source === SOURCE.adoptedStyleSheet &&
    event.timestamp - snapshotAt < SNAPSHOT_MS
  );
}

function isSize(event: RecordedEvent): boolean {
  return (
    event.type === EVENT.meta ||
    (event.type === EVENT.incremental &&
      (event.data as { source?: number } | undefined)?.source ===
        SOURCE.viewportResize)
  );
}

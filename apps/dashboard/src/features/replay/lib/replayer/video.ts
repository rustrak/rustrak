import type { VideoSegment } from '@/features/replay/lib/recording';
import { lastBefore } from './track';

/** How many videos after the one on screen are loaded before their turn. */
const AHEAD = 3;
/** How far a video may be from the clock before it is moved, in seconds. */
const DRIFT = 0.3;
/** How fast a video is run to a moment it could not be moved to. */
const CATCH_UP = 8;
/** How long a phone's frame lasts, in seconds: they record one a second. */
const FRAME = 1;
/** How long a moved video has to show its frame, in milliseconds. */
const GRACE = 100;

/**
 * The recorded screen of a phone: a video per segment, one on top of another,
 * of which only the one being played shows. Takes the place a recorded page
 * has in the player.
 */
export class RecordedScreen {
  private readonly loaded = new Map<number, HTMLVideoElement>();
  private current = -1;
  private speed = 1;
  /** What was last asked for, for a video that had not loaded by then. */
  private asked = { now: 0, playing: false };
  /** The video being run from its start, and those that were: `catchUp`. */
  private catching: HTMLVideoElement | undefined;
  private readonly ran = new WeakSet<HTMLVideoElement>();
  /** The time of the frame each video shows, none since it was moved. */
  private readonly shown = new WeakMap<HTMLVideoElement, number>();

  constructor(
    private readonly parent: HTMLElement,
    private readonly segments: VideoSegment[],
    private readonly source: (segmentId: number) => string,
    private readonly onResize: (width: number, height: number) => void,
  ) {}

  /** Everything there is to show is in the videos. */
  rebuild() {}
  apply() {}
  hover() {}
  focus() {}
  offsetOf() {
    return { x: 0, y: 0 };
  }

  setSpeed(speed: number) {
    this.speed = speed;
  }

  /** Whether the moment asked for is on screen, so the clock may go on. */
  ready(): boolean {
    const video = this.loaded.get(this.current);
    // One that cannot be played is a gap, not something to wait for.
    if (!video || video.error !== null) return true;
    return hasFrame(video) && video !== this.catching;
  }

  /** Shows the screen as it was at `now`, going on from there if playing. */
  settle(now: number, playing: boolean) {
    this.asked = { now, playing };
    const index = Math.max(0, lastBefore(this.segments, now));
    const segment = this.segments[index];
    if (!segment) return;
    if (index !== this.current) this.moveTo(index, segment);
    const video = this.loaded.get(index);
    if (!video) return;

    const length = Math.min(
      segment.duration / 1000,
      Number.isFinite(video.duration)
        ? video.duration
        : Number.POSITIVE_INFINITY,
    );
    const at = Math.min(Math.max(0, (now - segment.at) / 1000), length);
    if (video === this.catching && !this.caughtUp(video, at)) return;
    // Past its end, it stays on its last frame until the next one starts.
    const runs =
      playing && at < length && !(video.ended && at > length - DRIFT);
    this.move(video, at, runs);
    if (runs) {
      video.playbackRate = this.speed;
      if (video.paused) void video.play().catch(() => {});
    } else if (!video.paused) {
      video.pause();
    }
    if (hasFrame(video)) this.show(video);
  }

  /**
   * Chrome on a Mac loses the frames of some of the videos an iPhone records
   * when they are moved, showing none or another, and not when they play:
   * those are run to the moment from their start.
   */
  private catchUp(video: HTMLVideoElement) {
    this.catching = video;
    this.ran.add(video);
    video.currentTime = 0;
    const step = () => {
      if (this.catching !== video) return;
      this.settle(this.asked.now, this.asked.playing);
      requestAnimationFrame(step);
    };
    requestAnimationFrame(step);
  }

  /** Whether a video run from its start got to `at`; it goes on if not. */
  private caughtUp(video: HTMLVideoElement, at: number): boolean {
    if (video.seeking) return false;
    const past = video.currentTime - at;
    if (past > DRIFT) {
      // An earlier moment was asked for on the way.
      video.currentTime = 0;
      return false;
    }
    if (past >= 0 || video.ended) {
      this.catching = undefined;
      return true;
    }
    video.playbackRate = CATCH_UP;
    if (video.paused) void video.play().catch(() => {});
    return false;
  }

  /** Moves a video to `at`, unless it is already about there. */
  private move(video: HTMLVideoElement, at: number, runs: boolean) {
    const near = this.ran.has(video) ? DRIFT : 0.01;
    const drift = runs && !video.paused ? DRIFT * this.speed : near;
    if (!video.seeking && Math.abs(video.currentTime - at) > drift) {
      this.shown.delete(video);
      video.currentTime = at;
    }
  }

  destroy() {
    this.catching = undefined;
    for (const index of this.loaded.keys()) this.unload(index);
  }

  private moveTo(index: number, segment: VideoSegment) {
    this.loaded.get(this.current)?.pause();
    for (const other of this.loaded.keys()) {
      // The one on screen stays until the next has something to show.
      const kept = other === this.current;
      if (!kept && (other < index - 1 || other > index + AHEAD)) {
        this.unload(other);
      }
    }
    this.current = index;
    this.catching = undefined;
    for (let i = index; i <= index + AHEAD; i++) this.load(i);
    this.onResize(segment.width, segment.height);
  }

  private load(index: number) {
    const segment = this.segments[index];
    if (!segment || this.loaded.has(index)) return;
    const video = this.parent.ownerDocument.createElement('video');
    // Without both, a phone's browser plays none on its own.
    video.muted = true;
    video.playsInline = true;
    video.preload = 'auto';
    video.style.cssText =
      'position:absolute;inset:0;width:100%;height:100%;visibility:hidden';
    // Paused, nothing else would show a frame that came late.
    // Its events can arrive once it was unloaded, or loaded again as another.
    const isCurrent = () =>
      index === this.current && this.loaded.get(index) === video;
    const again = () => {
      if (isCurrent()) this.settle(this.asked.now, this.asked.playing);
    };
    video.addEventListener('loadeddata', again);
    let check: ReturnType<typeof setTimeout> | undefined;
    video.addEventListener('seeked', () => {
      again();
      clearTimeout(check);
      check = setTimeout(() => {
        if (isCurrent() && !this.catching && this.astray(video)) {
          this.catchUp(video);
        }
      }, GRACE);
    });
    this.watch(video);
    video.src = this.source(segment.id);
    this.loaded.set(index, video);
    // Under the pointer, which the player draws.
    this.parent.prepend(video);
  }

  /** Keeps the time of the frame on screen. */
  private watch(video: HTMLVideoElement) {
    video.requestVideoFrameCallback?.((_, { mediaTime }) => {
      this.shown.set(video, mediaTime);
      this.watch(video);
    });
  }

  /** Whether a moved video shows no frame, or not that of its moment. */
  private astray(video: HTMLVideoElement): boolean {
    // Only Chrome loses them, and others may be slower to tell.
    if (!navigator.userAgent.includes('Chrome/') || video.seeking) return false;
    const shown = this.shown.get(video);
    if (shown === undefined) return true;
    const late = video.currentTime - shown;
    return late < -0.05 || late > FRAME + 0.05;
  }

  private unload(index: number) {
    const video = this.loaded.get(index);
    this.loaded.delete(index);
    if (!video) return;
    // A video let go of keeps its decoder until it has nothing to play.
    video.removeAttribute('src');
    video.load();
    video.remove();
  }

  private show(video: HTMLVideoElement) {
    for (const other of this.loaded.values()) {
      other.style.visibility = other === video ? 'visible' : 'hidden';
    }
  }
}

function hasFrame(video: HTMLVideoElement): boolean {
  return video.readyState >= HTMLMediaElement.HAVE_CURRENT_DATA;
}

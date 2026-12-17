/**
 * Every word the player says on its own. English when nothing is given, which
 * is what Storybook reads; the app passes the reader's.
 */
export interface ReplayPlayerLabels {
  play: string;
  pause: string;
  back: string;
  forward: string;
  position: string;
  speed: string;
  skipInactive: string;
  fullScreen: string;
  exitFullScreen: string;
  /** Names the address when it is a menu of the pages gone through. */
  pages: string;
  /** Names the marks of the timeline as a group. */
  marks: string;
  /** A mark that stands for several. */
  events: (count: number) => string;
  /** What a card leaves out, after naming the first few. */
  more: (count: number) => string;
}

export const ENGLISH_LABELS: ReplayPlayerLabels = {
  play: 'Play',
  pause: 'Pause',
  back: 'Back 10 seconds',
  forward: 'Forward 10 seconds',
  position: 'Position',
  speed: 'Speed',
  skipInactive: 'Skip inactivity',
  fullScreen: 'Full screen',
  exitFullScreen: 'Exit full screen',
  pages: 'Pages visited',
  marks: 'Events',
  events: (count) => `${count} events`,
  more: (count) => `${count} more`,
};

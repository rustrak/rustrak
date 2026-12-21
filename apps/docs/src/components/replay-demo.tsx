import {
  ClickIcon,
  ConsoleIcon,
  cn,
  ErrorIcon,
  formatClock,
  type IconComponent,
  Input,
  IssuesIcon,
  NavigationIcon,
  NetworkIcon,
  type ReplayMark,
  ReplayPlayer,
  SearchIcon,
  SegmentedControl,
  SegmentedItem,
  Tab,
  TabList,
  Tabs,
} from '@rustrak/ui';
import { useEffect, useRef, useState } from 'react';
import { AppFrame } from './product';
import { PAGE, V, Visit } from './replay-visit';

/**
 * The replay page of `apps/dashboard` (features/replay/ui/components/
 * replay-view.tsx), playing the Hvile visit: the player of `@rustrak/ui` with
 * its timeline, and the Activity beside it. It plays on its own while nobody
 * touches it, again and again; a touch hands the clock to the reader.
 */

const TOTAL = V.end * 1000;
const ORIGIN = 'https://hvile.example';
const THREW = "Cannot read properties of undefined (reading 'id')";

type Kind = 'action' | 'network' | 'console' | 'error';
interface Row {
  key: string;
  /** Seconds of the visit. */
  at: number;
  /** Left out, the row is a page. */
  kind?: Kind;
  label?: string;
  detail: string;
  end?: string;
  bad?: boolean;
}

const ROWS: Row[] = [
  { key: 'home', at: 0, detail: '/' },
  {
    key: 'cabins',
    at: 0.12,
    kind: 'network',
    label: 'GET 200',
    detail: '/api/cabins',
    end: '61 ms',
  },
  {
    key: 'card',
    at: V.card,
    kind: 'action',
    label: 'Click',
    detail: 'a.cabin-card',
  },
  { key: 'skarv', at: V.page, detail: '/cabins/skarv' },
  {
    key: 'nights',
    at: V.page + 0.14,
    kind: 'network',
    label: 'GET 200',
    detail: '/api/nights',
    end: '84 ms',
  },
  {
    key: 'from',
    at: V.from,
    kind: 'action',
    label: 'Click',
    detail: 'button.day',
  },
  { key: 'to', at: V.to, kind: 'action', label: 'Click', detail: 'button.day' },
  {
    key: 'reserve',
    at: V.reserve,
    kind: 'action',
    label: 'Click',
    detail: 'button.reserve',
  },
  {
    key: 'post',
    at: V.crash - 0.02,
    kind: 'network',
    label: 'POST 409',
    detail: '/api/bookings',
    end: '423 ms',
    bad: true,
  },
  {
    key: 'log',
    at: V.crash - 0.01,
    kind: 'console',
    detail: 'nights_unavailable',
    bad: true,
  },
  {
    key: 'error',
    at: V.crash,
    kind: 'error',
    label: 'TypeError',
    detail: THREW,
    bad: true,
  },
];

const ICON: Record<Kind, IconComponent> = {
  action: ClickIcon,
  network: NetworkIcon,
  console: ConsoleIcon,
  error: ErrorIcon,
};

const PAGES = ROWS.filter((row) => !row.kind).map((row) => ({
  at: row.at * 1000,
  url: ORIGIN + row.detail,
}));

const MARKS: ReplayMark[] = ROWS.filter(
  (row) => row.kind === 'action' || (row.bad && row.kind !== 'console'),
).map((row) => ({
  id: row.key,
  at: row.at * 1000,
  icon: ICON[row.kind as Kind],
  label: row.label,
  detail: row.detail,
  tone: row.bad ? 'error' : undefined,
}));

/** Seconds it rests on the error page before it starts over. */
const REST = 2.5;
const NOOP = () => {};

export function ReplayDemo() {
  return (
    // Taller than the frame, so the sheet runs off its bottom edge as the other
    // shots do; the padding keeps the controls above that edge.
    <AppFrame
      section="replays"
      trail={[{ label: 'Anonymous' }]}
      className="h-[calc(100%+1.5rem)] shrink-0"
    >
      <Replay />
    </AppFrame>
  );
}

/** Loops while it is on screen; with reduced motion it stays on the error. */
function Replay() {
  const root = useRef<HTMLDivElement>(null);
  const [time, setTime] = useState(0);
  const [still, setStill] = useState(false);

  useEffect(() => {
    const motion = matchMedia('(prefers-reduced-motion: reduce)');
    const sync = () => setStill(motion.matches);
    sync();
    motion.addEventListener('change', sync);
    return () => motion.removeEventListener('change', sync);
  }, []);

  useEffect(() => {
    if (still) {
      setTime(V.crash * 1000);
      return;
    }
    let frame = 0;
    let last = 0;
    const tick = (now: number) => {
      // A hidden tab stops the frames: its time away is not played.
      const step = last ? Math.min(now - last, 100) : 0;
      last = now;
      setTime((at) => (at + step >= TOTAL + REST * 1000 ? 0 : at + step));
      frame = requestAnimationFrame(tick);
    };
    const watch = new IntersectionObserver(([entry]) => {
      cancelAnimationFrame(frame);
      last = 0;
      if (entry.isIntersecting) frame = requestAnimationFrame(tick);
    });
    if (root.current) watch.observe(root.current);
    return () => {
      watch.disconnect();
      cancelAnimationFrame(frame);
    };
  }, [still]);

  const shown = Math.min(time, TOTAL);
  return (
    <div ref={root} className="flex h-full flex-col pb-6">
      <header className="flex shrink-0 flex-col gap-1 border-border-divider border-b px-6 py-4">
        <h3 className="font-semibold text-fg text-title">Anonymous</h3>
        <p className="flex gap-2 text-fg-subtle text-meta">
          {[
            '2 minutes ago',
            formatClock(V.end),
            '1 error',
            'Chrome 142 · macOS',
            'hvile@2.8.0',
            'production',
          ].map((item, i) => (
            <span
              key={item}
              className={cn(
                'flex gap-2',
                item === '1 error' && 'text-sev-error-fg',
              )}
            >
              {i > 0 ? <span className="text-fg-ghost">·</span> : null}
              {item}
            </span>
          ))}
        </p>
      </header>
      <div className="grid min-h-0 flex-1 grid-cols-[minmax(0,1fr)_25rem]">
        <ReplayPlayer
          playing={!still && time < TOTAL}
          time={shown}
          total={TOTAL}
          speed={1}
          pages={PAGES}
          marks={MARKS}
          className="min-h-0"
          onToggle={NOOP}
          onSeek={NOOP}
          onSpeedChange={NOOP}
        >
          <Stage t={shown / 1000} />
        </ReplayPlayer>
        <Activity time={shown / 1000} />
      </div>
    </div>
  );
}

/** The recorded page, fitted to the stage as the dashboard's replayer fits it. */
function Stage({ t }: { t: number }) {
  const box = useRef<HTMLDivElement>(null);
  const [scale, setScale] = useState(0.5);
  useEffect(() => {
    const fit = new ResizeObserver(([entry]) => {
      const { width, height } = entry.contentRect;
      setScale(Math.min(width / PAGE.w, height / PAGE.h));
    });
    if (box.current) fit.observe(box.current);
    return () => fit.disconnect();
  }, []);
  return (
    <div
      ref={box}
      className="absolute inset-4 flex items-center justify-center"
    >
      <div
        className="relative shrink-0 overflow-hidden rounded-sm"
        style={{ width: PAGE.w * scale, height: PAGE.h * scale }}
      >
        <div
          className="origin-top-left"
          style={{ transform: `scale(${scale})` }}
        >
          <Visit t={t} />
        </div>
      </div>
    </div>
  );
}

const ROW =
  'grid w-full grid-cols-[2.5rem_0.875rem_minmax(0,1fr)_auto] items-center gap-2.5 px-5 text-left text-meta';

/** replay-activity.tsx: the session written down, following the player. */
function Activity({ time }: { time: number }) {
  const current = ROWS.findLastIndex((row) => row.at <= time);
  return (
    <div className="flex min-h-0 flex-col border-border-divider border-l">
      <Tabs value="activity">
        <TabList className="[&_[data-slot=tab-strip]]:px-5">
          <Tab size="sm" className="h-10" value="activity">
            Activity
          </Tab>
          <Tab size="sm" className="h-10" value="details">
            Details
          </Tab>
        </TabList>
      </Tabs>
      <div className="flex shrink-0 flex-col gap-2 border-border-divider border-b px-5 py-3">
        <Input
          type="search"
          size="sm"
          leading={<SearchIcon size="md" />}
          readOnly
          placeholder="Search the activity..."
          aria-label="Search the activity"
        />
        <SegmentedControl
          aria-label="Show"
          className="w-full [&>[role=radio]]:min-w-0 [&>[role=radio]]:flex-auto [&>[role=radio]]:px-2"
          value="all"
        >
          <SegmentedItem value="all">All</SegmentedItem>
          <SegmentedItem value="action">Actions</SegmentedItem>
          <SegmentedItem value="error">Errors</SegmentedItem>
          <SegmentedItem value="console">Console</SegmentedItem>
          <SegmentedItem value="network">Network</SegmentedItem>
        </SegmentedControl>
      </div>
      <ul aria-label="Activity" className="min-h-0 flex-1 overflow-y-auto pb-4">
        {ROWS.map((row, i) => (
          <li key={row.key} className="relative">
            <RowView row={row} />
            {row.kind === 'error' && time >= row.at ? <Issue /> : null}
            {i === current ? (
              <span
                aria-hidden="true"
                className="pointer-events-none absolute inset-x-0 -bottom-px z-10 h-px bg-surface-brand"
              />
            ) : null}
          </li>
        ))}
      </ul>
    </div>
  );
}

function RowView({ row }: { row: Row }) {
  const at = (
    <span className="font-mono text-fg-ghost text-mono-sm tabular-nums">
      {formatClock(row.at)}
    </span>
  );
  if (!row.kind) {
    return (
      <div className={cn(ROW, 'h-9 border-border-divider border-b bg-surface')}>
        {at}
        <NavigationIcon size="lg" className="text-fg-subtle" />
        <span className="truncate font-medium text-fg">{row.detail}</span>
      </div>
    );
  }
  const Icon = ICON[row.kind];
  return (
    <div className={cn(ROW, 'h-8')}>
      {at}
      <Icon
        size="lg"
        className={cn('shrink-0 text-fg-ghost', row.bad && 'text-sev-error-fg')}
      />
      <span className="flex min-w-0 items-baseline gap-2">
        {row.label ? (
          <span
            className={cn(
              'shrink-0 font-medium text-fg-secondary tabular-nums',
              row.bad && 'text-sev-error-fg',
            )}
          >
            {row.label}
          </span>
        ) : null}
        <span
          className={cn(
            'min-w-0 truncate font-mono text-fg-subtle text-mono-sm',
            row.kind === 'console' && 'text-fg-secondary',
          )}
        >
          {row.detail}
        </span>
      </span>
      {row.end ? (
        <span className="text-fg-ghost text-mono-sm tabular-nums">
          {row.end}
        </span>
      ) : (
        <span />
      )}
    </div>
  );
}

/** The error, open under its row, with the issue it raised. */
function Issue() {
  return (
    <div className="flex flex-col gap-2 border-border-divider border-y bg-surface px-5 py-3 text-meta">
      <p className="font-mono text-fg-secondary text-mono-sm">
        TypeError: {THREW}
      </p>
      <p className="font-mono text-fg-subtle text-mono-sm">
        at reserve (src/booking/reserve.ts:4:38)
      </p>
      <span className="flex items-center gap-1.5 self-start text-fg">
        <IssuesIcon size="md" className="text-fg-subtle" />
        Open issue
        <span className="font-mono text-fg-subtle text-mono-sm">
          HVILE-WEB-7
        </span>
      </span>
    </div>
  );
}

import {
  Button,
  ChevronRightIcon,
  cn,
  focusRingInset,
  formatClock,
  Input,
  NavigationIcon,
  NetworkIcon,
  SearchIcon,
  SegmentedControl,
  SegmentedItem,
  urlPath,
} from '@rustrak/ui';
import {
  memo,
  type ReactNode,
  useEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import {
  type ActivityFilter,
  type ActivityItem,
  type ActivityRow,
  activityRows,
  itemTone,
  type Visit,
} from '@/features/replay/lib/activity';
import { indexAt } from '@/features/replay/lib/frames';
import { useActivityText } from '@/features/replay/ui/hooks/use-activity-text';
import { useTranslations } from '@/shared/i18n/use-translations';
import { Link } from '@/shared/ui/components/link';
import { ActivityIcon } from './activity-icon';
import { NetworkDetail } from './network-detail';

/**
 * Everything that happened, in one list under the page it happened on. It
 * follows the playhead, which a line marks; a row moves the playhead to it
 * and opens there what it has to say.
 */
export function ReplayActivity({
  projectId,
  items,
  visits,
  start,
  now,
  playing,
  filter,
  onFilter,
  selected,
  onSelect,
  onSeek,
}: {
  projectId: number;
  items: ActivityItem[];
  visits: Visit[];
  /** When the recording started and where the playhead is, in Unix ms. */
  start: number;
  now: number;
  playing: boolean;
  filter: ActivityFilter;
  onFilter: (filter: ActivityFilter) => void;
  /** The open row, by its item's key: a new object each time it is chosen. */
  selected?: { key: string };
  onSelect: (item: ActivityItem | undefined) => void;
  onSeek: (offset: number) => void;
}) {
  const t = useTranslations('replays');
  const [unfolded, setUnfolded] = useState<ReadonlySet<string>>(new Set());
  const rows = useMemo(() => {
    const folded = activityRows(items, visits, filter.kind, filter.search);
    return folded.flatMap((row): (ActivityRow & { nested?: boolean })[] =>
      row.type === 'requests' && unfolded.has(row.key)
        ? [
            row,
            ...row.items.map((item) => ({
              type: 'item' as const,
              key: item.key,
              at: item.at,
              item,
              nested: true,
            })),
          ]
        : [row],
    );
  }, [items, visits, filter, unfolded]);
  const current = indexAt(rows, now);
  const list = useRef<HTMLUListElement>(null);

  // While it plays, the list keeps up, as a transcript does; paused, it stays
  // where its reader left it.
  useEffect(() => {
    if (!playing) return;
    list.current?.children[current]?.scrollIntoView({ block: 'nearest' });
  }, [current, playing]);
  // A mark of the timeline opens a row that may be anywhere in the list.
  useEffect(() => {
    if (!selected) return;
    list.current
      ?.querySelector(`[data-key="${CSS.escape(selected.key)}"]`)
      ?.scrollIntoView({ block: 'nearest' });
  }, [selected]);

  const toggleRun = (key: string) =>
    setUnfolded((keys) => {
      const next = new Set(keys);
      if (!next.delete(key)) next.add(key);
      return next;
    });

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex shrink-0 flex-col gap-2 border-border-divider border-b px-5 py-3">
        <Input
          type="search"
          size="sm"
          leading={<SearchIcon size="md" />}
          value={filter.search}
          placeholder={t('activity.search')}
          aria-label={t('activity.search')}
          onChange={(e) => onFilter({ ...filter, search: e.target.value })}
        />
        <SegmentedControl
          aria-label={t('activity.filter')}
          className="w-full [&>[role=radio]]:min-w-0 [&>[role=radio]]:flex-auto [&>[role=radio]]:px-2"
          value={filter.kind}
          onValueChange={(kind) =>
            onFilter({ ...filter, kind: kind as ActivityFilter['kind'] })
          }
        >
          <SegmentedItem value="all">{t('activity.all')}</SegmentedItem>
          <SegmentedItem value="action">{t('activity.actions')}</SegmentedItem>
          <SegmentedItem value="error">{t('panels.errors')}</SegmentedItem>
          <SegmentedItem value="console">{t('panels.console')}</SegmentedItem>
          <SegmentedItem value="network">{t('panels.network')}</SegmentedItem>
        </SegmentedControl>
      </div>

      {rows.length === 0 ? (
        <p className="px-4 py-10 text-center text-fg-subtle text-meta">
          {filter.search
            ? t('activity.noMatch')
            : filter.kind === 'all' || filter.kind === 'action'
              ? t('activity.empty')
              : t(`panels.empty.${EMPTY[filter.kind]}`)}
        </p>
      ) : (
        <ul
          ref={list}
          aria-label={t('activity.tab')}
          className="min-h-0 flex-1 overflow-y-auto pb-4 max-lg:max-h-[32rem]"
        >
          {rows.map((row, i) => (
            <li
              key={row.key}
              data-key={row.key}
              className={cn(
                'relative scroll-mt-9',
                row.type === 'page' && 'sticky top-0 z-10 scroll-mt-0',
              )}
            >
              <Row
                row={row}
                at={formatClock(Math.max(0, row.at - start) / 1000)}
                open={row.key === selected?.key || unfolded.has(row.key)}
                projectId={projectId}
                onSelect={onSelect}
                onSeek={() => onSeek(row.at - start)}
                onToggle={() => toggleRun(row.key)}
              />
              {i === current ? (
                <span
                  aria-hidden="true"
                  className="pointer-events-none absolute inset-x-0 -bottom-px z-10 h-px bg-surface-brand"
                />
              ) : null}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

function Row({
  row,
  at,
  open,
  projectId,
  onSelect,
  onSeek,
  onToggle,
}: {
  row: ActivityRow & { nested?: boolean };
  /** On the clock of the player. */
  at: string;
  open: boolean;
  projectId: number;
  onSelect: (item: ActivityItem | undefined) => void;
  onSeek: () => void;
  onToggle: () => void;
}) {
  switch (row.type) {
    case 'page':
      return <PageRow url={row.visit.url} at={at} onClick={onSeek} />;
    case 'requests':
      return (
        <RunRow
          count={row.items.length}
          at={at}
          open={open}
          onClick={onToggle}
        />
      );
    case 'item':
      return (
        <>
          <ItemRow
            item={row.item}
            at={at}
            open={open}
            nested={row.nested}
            onSelect={onSelect}
          />
          {open ? <ItemDetail item={row.item} projectId={projectId} /> : null}
        </>
      );
  }
}

const EMPTY = {
  error: 'errors',
  console: 'console',
  network: 'network',
} as const;

const ROW =
  'grid w-full grid-cols-[2.5rem_0.875rem_minmax(0,1fr)_auto] items-center gap-2.5 px-5 text-left text-meta';

function Time({ children }: { children: ReactNode }) {
  return (
    <span className="font-mono text-fg-ghost text-mono-sm tabular-nums">
      {children}
    </span>
  );
}

/** Where what follows happened; it stays on top while its rows go by. */
const PageRow = memo(function PageRow({
  url,
  at,
  onClick,
}: {
  url: string;
  at: string;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      title={url}
      className={cn(
        ROW,
        'h-9 border-border-divider border-b bg-surface hover:bg-surface-hover',
        focusRingInset,
      )}
    >
      <Time>{at}</Time>
      <NavigationIcon size="lg" className="text-fg-subtle" />
      <span className="truncate font-medium text-fg">
        {urlPath(url) || '–'}
      </span>
    </button>
  );
}, sameButHandler);

/** Requests that all went well, in one line until asked for. */
const RunRow = memo(function RunRow({
  count,
  at,
  open,
  onClick,
}: {
  count: number;
  at: string;
  open: boolean;
  onClick: () => void;
}) {
  const t = useTranslations('replays');
  return (
    <button
      type="button"
      aria-expanded={open}
      onClick={onClick}
      className={cn(ROW, 'h-8 hover:bg-surface-hover', focusRingInset)}
    >
      <Time>{at}</Time>
      <NetworkIcon size="lg" className="text-fg-ghost" />
      <span className="truncate text-fg-subtle">
        {t('activity.requests', { count })}
      </span>
      <ChevronRightIcon
        size="sm"
        className={cn('text-fg-ghost', open && 'rotate-90')}
      />
    </button>
  );
}, sameButHandler);

const ItemRow = memo(function ItemRow({
  item,
  at,
  open,
  nested,
  onSelect,
}: {
  item: ActivityItem;
  at: string;
  open: boolean;
  nested?: boolean;
  onSelect: (item: ActivityItem | undefined) => void;
}) {
  const { label, detail } = useActivityText()(item);
  const tone = itemTone(item);
  return (
    <button
      type="button"
      aria-expanded={open}
      onClick={() => onSelect(open ? undefined : item)}
      className={cn(
        ROW,
        'h-8',
        nested && 'pl-8',
        open ? 'bg-surface-selected' : 'hover:bg-surface-hover',
        focusRingInset,
      )}
    >
      <Time>{at}</Time>
      <ActivityIcon item={item} />
      <span className="flex min-w-0 items-baseline gap-2">
        {label ? (
          <span
            className={cn(
              'shrink-0 font-medium text-fg-secondary tabular-nums',
              tone === 'error' && 'text-sev-error-fg',
              tone === 'warning' && 'text-sev-warning-fg',
            )}
          >
            {label}
          </span>
        ) : null}
        <span
          className={cn(
            'min-w-0 truncate font-mono text-fg-subtle text-mono-sm',
            item.kind === 'console' && 'text-fg-secondary',
          )}
        >
          {detail}
        </span>
      </span>
      {item.kind === 'network' ? (
        <span className="text-fg-ghost text-mono-sm tabular-nums">
          {item.request.duration} ms
        </span>
      ) : (
        <ChevronRightIcon
          size="sm"
          className={cn('text-fg-ghost', open && 'rotate-90')}
        />
      )}
    </button>
  );
}, sameButHandler);

/**
 * The playhead moves ten times a second and a replay can have thousands of
 * rows: one is drawn again only when what it shows changes. Its handlers are
 * made anew each time but always do the same for the same row.
 */
function sameButHandler<T extends object>(before: T, after: T): boolean {
  return (Object.keys(after) as (keyof T)[]).every(
    (key) => typeof after[key] === 'function' || before[key] === after[key],
  );
}

/** What a row says in full, under it. */
function ItemDetail({
  item,
  projectId,
}: {
  item: ActivityItem;
  projectId: number;
}) {
  const t = useTranslations('replays');
  const { detail } = useActivityText()(item);
  return (
    <div className="border-border-divider border-y bg-surface px-5 py-3 text-meta">
      {item.kind === 'network' ? (
        <NetworkDetail request={item.request} />
      ) : (
        <p
          className={cn(
            'max-h-60 overflow-y-auto whitespace-pre-wrap break-words text-fg-secondary',
            item.kind !== 'error' && 'font-mono text-mono',
          )}
        >
          {detail || '–'}
        </p>
      )}
      {item.kind === 'error' ? (
        <Button
          size="sm"
          className="mt-3"
          render={
            <Link
              href={`/projects/${projectId}/issues/${item.error.issue_id}/events/${item.error.id}`}
            />
          }
        >
          {t('activity.openIssue')}
        </Button>
      ) : null}
    </div>
  );
}

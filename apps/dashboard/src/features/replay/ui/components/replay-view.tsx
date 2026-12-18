import type { Replay, ReplayError } from '@rustrak/client';
import { Button, LinkIcon, Tab, TabList, Tabs, Tooltip } from '@rustrak/ui';
import { useState } from 'react';
import {
  type ActivityFilter,
  type ActivityItem,
  NO_FILTER,
} from '@/features/replay/lib/activity';
import type { RecordedEvent } from '@/features/replay/lib/recording';
import { useReplayActivity } from '@/features/replay/ui/hooks/use-replay-activity';
import { useReplayer } from '@/features/replay/ui/hooks/use-replayer';
import { useTranslations } from '@/shared/i18n/use-translations';
import { useCopy } from '@/shared/ui/hooks/use-copy';
import { ReplayActivity } from './replay-activity';
import { ReplayDetails } from './replay-details';
import { ReplayPlayer } from './replay-player';

type RailTab = 'activity' | 'details';

/**
 * A replay's page: the player, and beside it what happened as it played and
 * whose session it was. A mark on the timeline and a row of the list are the
 * same event, so choosing either chooses both.
 */
export function ReplayView({
  projectId,
  replay,
  events,
  errors,
  startAt,
}: {
  projectId: number;
  replay: Replay;
  events: RecordedEvent[];
  errors: ReplayError[];
  /** Seconds from the start to open on, from a shared link. */
  startAt?: number;
}) {
  const t = useTranslations('replays');
  const { frames, visits, items } = useReplayActivity(
    events,
    errors,
    replay.url ?? undefined,
  );
  const player = useReplayer({
    projectId,
    replayId: replay.id,
    events,
    startAt: (startAt ?? 0) * 1000,
  });
  const { copy } = useCopy();
  const [tab, setTab] = useState<RailTab>('activity');
  const [filter, setFilter] = useState<ActivityFilter>(NO_FILTER);
  const [selected, setSelected] = useState<{ key: string }>();

  const select = (item: ActivityItem | undefined) => {
    setSelected(item && { key: item.key });
    if (item) player.seek(item.at - player.start);
  };
  // From the timeline, the row may be behind the other tab or a filter.
  const reveal = (item: ActivityItem) => {
    setTab('activity');
    setFilter((now) =>
      now.search === '' && (now.kind === 'all' || now.kind === item.kind)
        ? now
        : NO_FILTER,
    );
    setSelected({ key: item.key });
  };
  const copyLink = () => {
    const url = new URL(window.location.href);
    url.search = `?t=${Math.floor(player.time / 1000)}`;
    void copy(url.href, t('player.linkCopied'));
  };

  if (events.length < 2) {
    return (
      <p className="p-page-gutter text-fg-subtle text-meta">
        {t('player.empty')}
      </p>
    );
  }
  return (
    <div className="grid min-h-0 flex-1 max-lg:overflow-y-auto lg:grid-cols-[minmax(0,1fr)_clamp(23rem,30vw,32rem)]">
      <ReplayPlayer
        player={player}
        visits={visits}
        items={items}
        onSelect={reveal}
        shortcuts
        className="max-lg:h-[min(36rem,75dvh)]"
        actions={
          <Tooltip content={t('player.copyLink')}>
            <Button
              size="sm"
              variant="ghost"
              icon={LinkIcon}
              aria-label={t('player.copyLink')}
              onClick={copyLink}
            />
          </Tooltip>
        }
      />
      <div className="flex min-h-0 flex-col border-border-divider max-lg:border-t lg:border-l">
        <Tabs value={tab} onValueChange={(next) => setTab(next as RailTab)}>
          <TabList className="[&_[data-slot=tab-strip]]:px-5">
            <Tab size="sm" className="h-10" value="activity">
              {t('activity.tab')}
            </Tab>
            <Tab size="sm" className="h-10" value="details">
              {t('details.tab')}
            </Tab>
          </TabList>
        </Tabs>
        {tab === 'activity' ? (
          <ReplayActivity
            projectId={projectId}
            items={items}
            visits={visits}
            start={player.start}
            now={player.start + player.time}
            playing={player.playing}
            filter={filter}
            onFilter={setFilter}
            selected={selected}
            onSelect={select}
            onSeek={player.seek}
          />
        ) : (
          <ReplayDetails
            projectId={projectId}
            replay={replay}
            frames={frames}
            start={player.start}
            total={player.total}
            onSeek={player.seek}
          />
        )}
      </div>
    </div>
  );
}

import {
  ReplayPlayer as Player,
  type ReplayMark,
  type ReplayPlayerLabels,
} from '@rustrak/ui';
import { type ReactNode, useMemo } from 'react';
import {
  type ActivityItem,
  itemTone,
  marked,
  type Visit,
} from '@/features/replay/lib/activity';
import { useActivityText } from '@/features/replay/ui/hooks/use-activity-text';
import type { ReplayerState } from '@/features/replay/ui/hooks/use-replayer';
import { useTranslations } from '@/shared/i18n/use-translations';
import { ACTIVITY_ICON } from './activity-icons';

/**
 * The design system's player over our engine: the recording's clock turned
 * into the session's, and its activity into marks.
 */
export function ReplayPlayer({
  player,
  visits,
  items,
  onSelect,
  ...props
}: {
  player: ReplayerState;
  visits: Visit[];
  items: ActivityItem[];
  /** A mark of the timeline was picked; the player is already going to it. */
  onSelect?: (item: ActivityItem) => void;
  shortcuts?: boolean;
  actions?: ReactNode;
  className?: string;
}) {
  const labels = usePlayerLabels();
  const text = useActivityText();
  const { start } = player;

  const pages = useMemo(
    () => visits.map(({ at, url }) => ({ at: at - start, url })),
    [visits, start],
  );
  const marks = useMemo(
    () =>
      items.filter(marked).map(
        (item): ReplayMark => ({
          id: item.key,
          at: item.at - start,
          icon: ACTIVITY_ICON[item.kind],
          tone: itemTone(item),
          ...text(item),
        }),
      ),
    [items, start, text],
  );

  return (
    <Player
      {...props}
      playing={player.playing}
      time={player.time}
      total={player.total}
      speed={player.speed}
      onToggle={player.toggle}
      onSeek={player.seek}
      onSpeedChange={player.setSpeed}
      // A phone's is a video, which has no quiet stretches to skip.
      skipInactive={player.mobile ? undefined : player.skipInactive}
      onSkipInactiveChange={player.setSkipInactive}
      pages={pages}
      marks={marks}
      idle={player.idle}
      labels={labels}
      onSelectMark={(mark) => {
        const item = items.find(({ key }) => key === mark.id);
        if (item) onSelect?.(item);
      }}
    >
      <div ref={player.box} className="absolute inset-0" />
    </Player>
  );
}

function usePlayerLabels(): ReplayPlayerLabels {
  const t = useTranslations('replays');
  return {
    play: t('player.play'),
    pause: t('player.pause'),
    back: t('player.back10'),
    forward: t('player.forward10'),
    position: t('player.position'),
    speed: t('player.speed'),
    skipInactive: t('player.skipInactive'),
    fullScreen: t('player.fullscreen'),
    exitFullScreen: t('player.exitFullscreen'),
    pages: t('player.pages'),
    marks: t('activity.tab'),
    events: (count) => t('activity.events', { count }),
    more: (count) => t('activity.more', { count }),
  };
}

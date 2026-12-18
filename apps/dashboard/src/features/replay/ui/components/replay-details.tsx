import type { Replay } from '@rustrak/client';
import { FactList, formatClock, RailBlock, Skeleton } from '@rustrak/ui';
import { useQuery } from '@tanstack/react-query';
import type { ReactNode } from 'react';
import { useFormatter } from 'use-intl';
import { replayQueries } from '@/features/replay/api/queries';
import type { ReplayFrames } from '@/features/replay/lib/frames';
import { useTranslations } from '@/shared/i18n/use-translations';
import { QueryState } from '@/shared/ui/components/query-state';
import { ReplayMemory } from './replay-memory';
import { ReplayTrace } from './replay-trace';

/**
 * Whose session it was and what surrounds it, read top to bottom: the
 * session, its traces, the page's memory, its tags and how the SDK was set
 * up. A block with nothing to show is left out.
 */
export function ReplayDetails({
  projectId,
  replay,
  frames,
  start,
  total,
  onSeek,
}: {
  projectId: number;
  replay: Replay;
  frames: ReplayFrames;
  /** When the recording started and how long it runs, in ms. */
  start: number;
  total: number;
  onSeek: (offset: number) => void;
}) {
  const t = useTranslations('replays');
  const format = useFormatter();
  const tags = useQuery(replayQueries.tags(projectId, replay.id));
  const session: [string, ReactNode][] = [
    [t('details.user'), replay.user ?? t('anonymous')],
    [
      t('details.started'),
      format.dateTime(new Date(replay.started_at), 'precise'),
    ],
    [t('columns.duration'), formatClock(replay.duration)],
    [t('columns.browser'), replay.browser],
    [t('columns.os'), replay.os],
    [t('release'), replay.release],
    [t('environment'), replay.environment],
    [t('details.id'), replay.id.replaceAll('-', '')],
  ];

  return (
    <div className="min-h-0 flex-1 overflow-y-auto">
      <RailBlock title={t('details.session')}>
        <Facts rows={session.filter(([, value]) => value)} />
      </RailBlock>
      <ReplayTrace
        projectId={projectId}
        replayId={replay.id}
        start={start}
        total={total}
        onSeek={onSeek}
      />
      {frames.memory.length > 0 ? (
        <RailBlock title={t('memory.used')}>
          <ReplayMemory samples={frames.memory} start={start} />
        </RailBlock>
      ) : null}
      <QueryState
        query={tags}
        title={t('tags.failed')}
        placeholder={<Skeleton className="m-4 h-32" />}
      >
        {(stored) =>
          stored.length === 0 ? null : (
            <RailBlock title={t('panels.tags')}>
              <Facts
                rows={stored.map((tag) => [tag.key, tag.values.join(', ')])}
              />
            </RailBlock>
          )
        }
      </QueryState>
      {frames.options.length > 0 ? (
        <RailBlock title={t('details.sdkOptions')}>
          <Facts
            rows={frames.options.map(([key, value]) => [
              key.replace('sdk.replay.', ''),
              value,
            ])}
          />
        </RailBlock>
      ) : null}
    </div>
  );
}

function Facts({ rows }: { rows: [string, ReactNode][] }) {
  return (
    <FactList
      facts={rows}
      className="gap-y-2"
      valueClassName="break-all text-right font-mono text-fg-secondary text-mono"
    />
  );
}

import type {
  ActivityEntry,
  IssueAggregates,
  IssueGitHub,
  IssueResponse,
} from '@rustrak/client';
import { RailBlock } from '@rustrak/ui';
import { useQuery } from '@tanstack/react-query';
import { IssueActivity } from '@/features/issue/ui/components/issue-activity';
import {
  type Assignable,
  IssueProperties,
} from '@/features/issue/ui/components/issue-properties';
import { TagDistribution } from '@/features/issue/ui/components/tag-distribution';
import { pluginQueries } from '@/features/plugin/api/queries';
import { issueReplays } from '@/features/replay/api/queries';
import { IssueReplays } from '@/features/replay/ui/components/issue-replays';
import { IssueCodeBlock } from '@/features/repository/ui/components/issue-code-block';
import { useTranslations } from '@/shared/i18n/use-translations';
import { usePermissionsLater } from '@/shared/ui/hooks/use-permissions';

/**
 * The rail: everything about the **issue**, beside the event being read.
 *
 * Ordered by how often it changes the reader's next move: who owns it and
 * how urgent it is, how widely it reaches, where its code lives, and what
 * has been said about it. A new kind of fact about an issue is a new block
 * here; the reading column stays the event's.
 */
export function EventRail({
  projectId,
  issueId,
  issue,
  aggregates,
  activity,
  code,
  connected,
  labCode,
  labConnected,
  members,
  me,
}: {
  projectId: number;
  issueId: string;
  issue: IssueResponse;
  aggregates: IssueAggregates | null;
  activity: ActivityEntry[];
  /** What GitHub says about the issue; `null` when it could not be loaded. */
  code: IssueGitHub | null;
  /** Whether the project has a repository. */
  connected: boolean;
  labCode: IssueGitHub | null;
  labConnected: boolean | null;
  members: Assignable[];
  me: number;
}) {
  const t = useTranslations('issues');
  // Who made a change through a plugin, by its name: already read for the
  // page's widgets.
  const plugins = useQuery(pluginQueries.list()).data;
  const tags = aggregates?.tags ?? [];
  // Replays that caught one of its errors; a reader who cannot see replays,
  // or an issue none recorded, gets no block.
  const seesReplays = usePermissionsLater().can('replays', 'read', projectId);
  const replayPage = useQuery({
    ...issueReplays(projectId, issueId),
    enabled: seesReplays,
  }).data;
  // Gated here too: a list read before the permission was taken stays cached.
  const replays = seesReplays ? (replayPage?.items ?? []) : [];
  // A connected repository with nothing to say about this issue gets no
  // block; an unconnected one gets the line that offers to connect it.
  const showCode =
    labConnected === false ||
    (labCode &&
      (labCode.suspect_commits.length > 0 || labCode.owners.length > 0)) ||
    !connected ||
    (!!code && (code.suspect_commits.length > 0 || code.owners.length > 0));

  return (
    <div className="flex flex-col">
      <RailBlock title={t('detail.properties')}>
        <IssueProperties
          issue={issue}
          projectId={projectId}
          members={members}
          me={me}
          userCount={aggregates?.user_count ?? 0}
        />
      </RailBlock>

      {tags.length > 0 ? (
        <RailBlock title={t('detail.tags')}>
          <TagDistribution tags={tags.slice(0, 6)} />
        </RailBlock>
      ) : null}

      {showCode ? (
        <RailBlock title={t('detail.code')}>
          <IssueCodeBlock
            projectId={projectId}
            code={code}
            connected={connected ?? false}
          />
          <IssueCodeBlock
            projectId={projectId}
            code={labCode}
            connected={labConnected}
            provider="gitlab"
          />
        </RailBlock>
      ) : null}

      {replays.length > 0 ? (
        <RailBlock title={t('detail.replays')}>
          <IssueReplays
            projectId={projectId}
            issueId={issueId}
            replays={replays}
            total={replayPage?.total_count ?? replays.length}
          />
        </RailBlock>
      ) : null}

      <RailBlock title={t('detail.activity')}>
        <IssueActivity
          projectId={projectId}
          issueId={issueId}
          activity={activity}
          pluginName={(id) => plugins?.find((p) => p.id === id)?.name ?? id}
        />
      </RailBlock>
    </div>
  );
}

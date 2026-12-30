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
  connected: boolean | null;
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

      <CodeRail
        projectId={projectId}
        code={code}
        connected={connected}
        labCode={labCode}
        labConnected={labConnected}
      />
      <ReplaysRail projectId={projectId} issueId={issueId} />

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

type Code = IssueGitHub | null;

function hasCode(code: Code) {
  return !!code && (code.suspect_commits.length > 0 || code.owners.length > 0);
}

/**
 * A connected repository with nothing to say about this issue gets no block.
 * The lines that offer to connect one only show once both reads say the project
 * has none (`null` is not known): using GitHub is not a reason to be asked for
 * GitLab on every issue.
 */
function CodeRail({
  projectId,
  code,
  connected,
  labCode,
  labConnected,
}: {
  projectId: number;
  code: Code;
  connected: boolean | null;
  labCode: Code;
  labConnected: boolean | null;
}) {
  const t = useTranslations('issues');
  const offer = connected === false && labConnected === false;
  if (!offer && !hasCode(code) && !hasCode(labCode)) return null;
  return (
    <RailBlock title={t('detail.code')}>
      <IssueCodeBlock
        projectId={projectId}
        code={code}
        connected={offer ? false : null}
      />
      <IssueCodeBlock
        projectId={projectId}
        code={labCode}
        connected={offer ? labConnected : null}
        provider="gitlab"
      />
    </RailBlock>
  );
}

/**
 * Replays that caught one of its errors; a reader who cannot see replays, or
 * an issue none recorded, gets no block.
 */
function ReplaysRail({
  projectId,
  issueId,
}: {
  projectId: number;
  issueId: string;
}) {
  const t = useTranslations('issues');
  const seesReplays = usePermissionsLater().can('replays', 'read', projectId);
  const page = useQuery({
    ...issueReplays(projectId, issueId),
    enabled: seesReplays,
  }).data;
  // Gated here too: a list read before the permission was taken stays cached.
  if (!seesReplays || !page?.items.length) return null;
  return (
    <RailBlock title={t('detail.replays')}>
      <IssueReplays
        projectId={projectId}
        issueId={issueId}
        replays={page.items}
        total={page.total_count ?? page.items.length}
      />
    </RailBlock>
  );
}

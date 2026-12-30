import type { IssueLink } from '@rustrak/client';
import {
  Button,
  CollapsePanelIcon,
  cn,
  ExpandPanelIcon,
  Tooltip,
} from '@rustrak/ui';
import { noop, useQuery, useSuspenseQuery } from '@tanstack/react-query';
import { createFileRoute } from '@tanstack/react-router';
import { type ReactNode, useDeferredValue, useState } from 'react';
import { eventQueries } from '@/features/event/api/queries';
import {
  type EventJumpTarget,
  eventJumpTargets,
} from '@/features/event/lib/event-jumps';
import { eventToMarkdown } from '@/features/event/lib/event-markdown';
import {
  readEventPayload,
  splitIssueTitle,
} from '@/features/event/lib/event-payload';
import { EventLoading } from '@/features/event/ui/components/event-loading';
import { issueQueries } from '@/features/issue/api/queries';
import { useAssignable } from '@/features/issue/ui/hooks/use-assignable';
import { pluginQueries } from '@/features/plugin/api/queries';
import { PluginWidgets } from '@/features/plugin/ui/components/plugin-widgets';
import { projectQueries } from '@/features/project/api/queries';
import { issueReplays } from '@/features/replay/api/queries';
import {
  githubQueries,
  repositoryQueries,
} from '@/features/repository/api/queries';
import { issueActions } from '@/features/repository/lib/issue-actions';
import { frameSourceUrl } from '@/features/repository/lib/source-url';
import { projectResource } from '@/features/repository/model/provider';
import { RepositoryIssueButton } from '@/features/repository/ui/components/repository-issue-button';
import { userQueries } from '@/features/user/api/queries';
import { startIfAllowed } from '@/shared/api/permissions';
import { useTranslations } from '@/shared/i18n/use-translations';
import { absoluteUrl } from '@/shared/lib/base-path';
import { usePageTrail } from '@/shared/ui/hooks/use-page-trail';
import { usePermissions } from '@/shared/ui/hooks/use-permissions';
import { EventNavigator } from './$eventId/-components/event-navigator';
import { EventRail } from './$eventId/-components/event-rail';
import { EventSections } from './$eventId/-components/event-sections';
import { EventTrends } from './$eventId/-components/event-trends';
import { IssueHeader } from './$eventId/-components/issue-header';

// Unloaded links are not an empty list. A disconnected repository keeps
// historical links available for viewing and unlinking.
function visibleLinks(code: { links: IssueLink[] } | null, connected: boolean) {
  return code && (connected || code.links.length > 0) ? code.links : null;
}

function eventReads(projectId: number, issueId: string, eventId: string) {
  return {
    issue: issueQueries.detail(projectId, issueId),
    event: eventQueries.detail(projectId, issueId, eventId),
    navigation: eventQueries.navigation(projectId, issueId, eventId),
    repository: githubQueries.repository(projectId),
    userReports: issueQueries.userReports(projectId, issueId),
    attachments: eventQueries.attachments(projectId, issueId, eventId),
    stats30d: issueQueries.stats(projectId, issueId, '30d'),
    aggregates: issueQueries.aggregates(projectId, issueId),
    activity: issueQueries.activity(projectId, issueId),
    code: githubQueries.issue(projectId, issueId),
    members: userQueries.members(projectId),
  };
}

export const Route = createFileRoute(
  '/_authenticated/projects/$id/issues/$issueId/events/$eventId',
)({
  // Every read is started here and none is waited on. The event and what
  // frames it are what the page suspends on; the trends, the rail and the
  // GitHub button render empty if they fail: an issue with no tags and a
  // failed aggregates read genuinely render the same panel, and neither is
  // worth taking the event view down for.
  loader: ({ context: { queryClient }, params }) => {
    const projectId = params.id;
    const reads = eventReads(projectId, params.issueId, params.eventId);
    void queryClient.query(reads.issue).catch(noop);
    void queryClient.query(reads.event).catch(noop);
    void queryClient.query(reads.navigation).catch(noop);
    // Its activity names the plugins that acted through them.
    void queryClient.query(pluginQueries.list()).catch(noop);
    startIfAllowed(
      queryClient,
      (p) => p.can('project-github', 'read', projectId),
      () => void queryClient.query(reads.repository).catch(noop),
    );
    for (const provider of ['gitlab', 'gitea'] as const) {
      const forge = repositoryQueries(provider);
      startIfAllowed(
        queryClient,
        (p) => p.can(projectResource[provider], 'read', projectId),
        () => void queryClient.query(forge.repository(projectId)).catch(noop),
      );
      void queryClient
        .query(forge.issue(projectId, params.issueId))
        .catch(noop);
    }
    void queryClient.infiniteQuery(reads.userReports).catch(noop);
    void queryClient.query(reads.attachments).catch(noop);
    void queryClient.query(reads.stats30d).catch(noop);
    void queryClient.query(reads.aggregates).catch(noop);
    void queryClient.query(reads.activity).catch(noop);
    void queryClient.query(reads.code).catch(noop);
    startIfAllowed(
      queryClient,
      (p) => p.can('project-members', 'read', projectId),
      () => void queryClient.query(reads.members).catch(noop),
    );
    startIfAllowed(
      queryClient,
      (p) => p.can('replays', 'read', projectId),
      () =>
        void queryClient
          .query(issueReplays(projectId, params.issueId))
          .catch(noop),
    );
  },
  pendingComponent: EventLoading,
  component: EventView,
});

/** Whether the project has a repository; `null` until a read allowed says so. */
function isConnected(
  allowed: boolean,
  read: { isSuccess: boolean; data?: unknown },
) {
  return allowed && read.isSuccess ? !!read.data : null;
}

/**
 * What a GitLab or Gitea repository says about the issue. Non-blocking: a read
 * that fails or is not allowed is `null`, never "none".
 */
function useForge(
  provider: 'gitlab' | 'gitea',
  projectId: number,
  issueId: string,
) {
  const permissions = usePermissions();
  const queries = repositoryQueries(provider);
  const allowed = permissions.can(projectResource[provider], 'read', projectId);
  const read = useQuery({
    ...queries.repository(projectId),
    enabled: allowed,
  });
  const repository = allowed ? read.data : null;
  const issue = useQuery(queries.issue(projectId, issueId));
  const code = issue.isSuccess ? issue.data : null;
  return {
    provider,
    code,
    connected: isConnected(allowed, read),
    actions: issueActions(code, permissions.can('issues', 'update', projectId)),
    sourceUrl: (frame: { filename?: string; lineno?: number | null }) =>
      repository &&
      frameSourceUrl(repository, frame.filename, frame.lineno, provider),
  };
}

/**
 * The event, a beat behind the address: stepping to the next event, or to
 * another issue, keeps the one on screen, dimmed, until the next is in,
 * rather than swapping the whole view for its skeleton.
 */
function EventView() {
  const live = Route.useParams();
  const params = useDeferredValue(live);
  const { id: projectId, issueId, eventId } = params;
  const reads = eventReads(projectId, issueId, eventId);
  // Only for the title: the event opens without it.
  const project = useQuery(projectQueries.detail(projectId)).data;
  const { data: issue } = useSuspenseQuery(reads.issue);
  const { data: event } = useSuspenseQuery(reads.event);
  const { data: navigation } = useSuspenseQuery(reads.navigation);
  const permissions = usePermissions();
  // Links to the source and assignees are extras: an issue opens without them.
  const hubRead = permissions.can('project-github', 'read', projectId);
  const hubQuery = useQuery({ ...reads.repository, enabled: hubRead });
  const repository = hubQuery.data ?? null;
  const gitlab = useForge('gitlab', projectId, issueId);
  const gitea = useForge('gitea', projectId, issueId);
  const attachments = useQuery(reads.attachments);
  const stats30d = useQuery(reads.stats30d).data ?? null;
  const aggregates = useQuery(reads.aggregates).data ?? null;
  const activity = useQuery(reads.activity).data ?? [];
  const code = useQuery(reads.code).data ?? null;
  const { me, members } = useAssignable(
    projectId,
    userQueries.members(projectId),
  );
  const t = useTranslations('projectPages');
  usePageTrail([{ label: issue.short_id, mono: true }]);
  const eventData = event.data as Record<string, unknown>;
  const payload = readEventPayload(eventData);
  const { has } = payload;
  const { type: titleType, message } = splitIssueTitle(
    issue.title,
    issue.value,
  );
  // One entry per section the event actually has. Labelled here rather than
  // in `eventJumpTargets` so every message key stays a literal the
  // message-keys architecture rule can check.
  const SECTION_LABELS: Record<EventJumpTarget, string> = {
    highlights: t('event.sectionHighlights'),
    stacktrace: t('event.sectionStackTrace'),
    breadcrumbs: t('event.sectionBreadcrumbs'),
    tags: t('event.sectionTags'),
    context: t('event.sectionContext'),
  };
  const jumps = eventJumpTargets(has).map((id) => ({
    id,
    label: SECTION_LABELS[id],
  }));

  const rail = (
    <EventRail
      projectId={projectId}
      issueId={issueId}
      issue={issue}
      aggregates={aggregates}
      activity={activity}
      repositories={[
        {
          provider: 'github',
          code,
          connected: isConnected(hubRead, hubQuery),
        },
        gitlab,
        gitea,
      ]}
      members={members}
      me={me}
    />
  );
  const sourceUrl = (frame: { filename?: string; lineno?: number | null }) => ({
    github:
      repository && frameSourceUrl(repository, frame.filename, frame.lineno),
    gitlab: gitlab.sourceUrl(frame),
    gitea: gitea.sourceUrl(frame),
  });
  const githubLinks = visibleLinks(code, !!repository);
  return (
    // On a phone the whole page scrolls as one; from lg the reading column
    // and the rail scroll on their own, under a header that stays.
    <div
      aria-busy={params !== live}
      className={cn(
        'flex h-full flex-col max-lg:overflow-y-auto',
        params !== live && 'opacity-60',
      )}
    >
      {project ? (
        <title>{t('projectTitle', { project: project.name })}</title>
      ) : null}
      <IssueHeader
        issue={issue}
        projectId={projectId}
        me={me}
        titleType={titleType}
        message={message}
        github={
          <>
            {githubLinks ? (
              <RepositoryIssueButton
                key={`github-${projectId}-${issue.id}`}
                provider="github"
                projectId={projectId}
                issueId={issue.id}
                links={githubLinks}
                canLink={repository != null}
              />
            ) : undefined}
            {[gitlab, gitea].map(
              ({ provider, actions }) =>
                actions && (
                  <RepositoryIssueButton
                    key={`${provider}-${projectId}-${issue.id}-${actions.canLink}`}
                    provider={provider}
                    projectId={projectId}
                    issueId={issue.id}
                    {...actions}
                  />
                ),
            )}
          </>
        }
        markdown={() =>
          eventToMarkdown({
            issue,
            event,
            projectId,
            // The event on screen, not the address: while the next event
            // loads, the address already names it.
            url: absoluteUrl(
              `/projects/${projectId}/issues/${issueId}/events/${eventId}`,
            ),
          })
        }
      />

      <div className="flex min-h-0 flex-1 max-lg:flex-col">
        <main className="min-w-0 flex-1 lg:overflow-y-auto">
          <div className="flex flex-col gap-5 px-page-gutter pb-8 pt-5">
            <EventTrends stats={stats30d} />

            <PluginWidgets
              zone="issue.details.after"
              projectId={projectId}
              props={{ projectId, issue: { id: issueId, title: issue.title } }}
            />

            <EventNavigator
              projectId={projectId}
              issueId={issueId}
              event={event}
              navigation={navigation}
              jumps={jumps}
            />

            {/* Keyed by the event, so another event starts with every row,
                tree and fold closed rather than as the last one left it. */}
            <EventSections
              key={event.id}
              projectId={projectId}
              issueId={issueId}
              attachments={attachments}
              event={event}
              payload={payload}
              eventData={eventData}
              sourceUrl={sourceUrl}
            />
          </div>
        </main>

        <IssueRail title={t('event.details')}>{rail}</IssueRail>
      </div>
    </div>
  );
}

/** Whether the reader last left the rail folded, in this browser. */
function railFolded(): boolean {
  try {
    return window.localStorage.getItem('rustrak:issue-rail') === 'folded';
  } catch {
    return false;
  }
}

/**
 * The rail, foldable from lg up. The arrows point where the rail goes: out
 * to the right when folding, back in from it when opening.
 *
 * Foldable so a long stack trace can have the width.
 * Folded, it leaves a strip with the way back in the same place; the choice
 * is remembered, since a reader who folds it once wants it folded on the
 * next issue too. Below lg it is not beside the page but under it, so there
 * is nothing to fold.
 */
function IssueRail({
  title,
  children,
}: {
  title: string;
  children: ReactNode;
}) {
  const tCommon = useTranslations('common');
  const [folded, setFolded] = useState(railFolded);

  // Remembered in the handler, not in the state updater: React may run an
  // updater twice, and writing storage is not something to do twice.
  const toggle = () => {
    const next = !folded;
    setFolded(next);
    try {
      window.localStorage.setItem(
        'rustrak:issue-rail',
        next ? 'folded' : 'open',
      );
    } catch {
      // Storage unavailable: the fold lasts as long as the page.
    }
  };

  return (
    <>
      {/* Folding is a desktop layout: below `lg` the rail is a section under
          the reading column with no way to unfold it, so there it is always
          shown, whatever was folded on a wider screen. */}
      {folded ? (
        <div className="hidden w-12 shrink-0 justify-center border-border-divider border-l bg-aside pt-3 lg:flex">
          <Tooltip content={tCommon('showSidebar')} side="left">
            <Button
              variant="ghost"
              size="sm"
              icon={CollapsePanelIcon}
              aria-label={tCommon('openSidebar')}
              onClick={toggle}
            />
          </Tooltip>
        </div>
      ) : null}
      <RailBody title={title} folded={folded} onFold={toggle}>
        {children}
      </RailBody>
    </>
  );
}

function RailBody({
  title,
  folded,
  onFold,
  children,
}: {
  title: string;
  folded: boolean;
  onFold: () => void;
  children: ReactNode;
}) {
  const tCommon = useTranslations('common');
  return (
    <aside
      aria-label={title}
      className={cn(
        'border-border-divider bg-aside max-lg:border-t lg:w-80 lg:shrink-0 lg:overflow-y-auto lg:border-l xl:w-88',
        folded && 'lg:hidden',
      )}
    >
      <div className="sticky top-0 z-10 hidden h-11 items-center justify-between border-border-divider border-b bg-aside ps-5 pe-3 lg:flex">
        <span className="text-card-title text-fg">{title}</span>
        <Tooltip content={tCommon('hideSidebar')} side="left">
          <Button
            variant="ghost"
            size="sm"
            icon={ExpandPanelIcon}
            aria-label={tCommon('closeSidebar')}
            onClick={onFold}
          />
        </Tooltip>
      </div>
      {children}
    </aside>
  );
}

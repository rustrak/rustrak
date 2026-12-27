import type { IssueResponse, UpdateIssueState } from '@rustrak/client';
import {
  Button,
  CopyIcon,
  CopyMarkdownIcon,
  DeleteIcon,
  LinkIcon,
  Menu,
  type MenuAction,
  MoreIcon,
  MuteIcon,
  NotificationIcon,
  ResolveIcon,
  SplitButton,
  StarIcon,
  Tooltip,
  UnresolveIcon,
} from '@rustrak/ui';
import { useMutation } from '@tanstack/react-query';
import { type ReactNode, useState } from 'react';
import { issueMutations } from '@/features/issue/api/mutations';
import { archiveActions } from '@/features/issue/model/archive';
import { toggleSpam } from '@/features/issue/model/feedback-mailbox';
import {
  type ArchiveChange,
  toggleArchive,
} from '@/features/issue/model/status';
import { useTranslations } from '@/shared/i18n/use-translations';
import { useCopy } from '@/shared/ui/hooks/use-copy';
import { usePermissionsLater } from '@/shared/ui/hooks/use-permissions';
import { useRouter } from '@/shared/ui/hooks/use-router';
import { useShortcuts } from '@/shared/ui/hooks/use-shortcuts';
import { useToastFailure } from '@/shared/ui/hooks/use-toast-failure';
import { DeleteIssuesDialog } from './issues-table/delete-issues-dialog';

/**
 * The writes against the issue, spoken on failure. Everything that changes
 * the issue -- the header's buttons, the rail's pickers, the keyboard -- goes
 * through this, so they all fail and settle the same way.
 */
export function useIssueChange(projectId: number, issue: IssueResponse) {
  const t = useTranslations('issues');
  const toastFailure = useToastFailure();
  const permissions = usePermissionsLater();
  const update = useMutation(issueMutations.update(projectId));
  const bookmark = useMutation({
    ...issueMutations.bookmark(projectId, issue.id),
    onError: (error) => toastFailure(t('toasts.bookmarkFailed'), error),
  });
  const subscribe = useMutation({
    ...issueMutations.subscribe(projectId, issue.id),
    onError: (error) => toastFailure(t('toasts.subscriptionFailed'), error),
  });

  return {
    isPending: update.isPending || bookmark.isPending || subscribe.isPending,
    /** Status, priority, assignee: `issues:update`. Bookmarks are the reader's own. */
    canUpdate: permissions.can('issues', 'update', projectId),
    canDelete: permissions.can('issues', 'delete', projectId),
    update: (body: UpdateIssueState, failed = t('toasts.updateFailed')) =>
      update.mutate(
        { issueId: issue.id, state: body },
        { onError: (error) => toastFailure(failed, error) },
      ),
    bookmark: () => bookmark.mutate(!issue.is_bookmarked),
    subscribe: () => subscribe.mutate(!issue.is_subscribed),
  };
}

interface IssueActionBarProps {
  issue: IssueResponse;
  projectId: number;
  /** The reader, for "assign to me". */
  me: number;
  /** The repository controls, when the project has linked providers. */
  extra?: ReactNode;
  /** Opens the page's release picker, for "resolve in another release". */
  chooseRelease?: () => void;
  /** The event on screen as Markdown, for "copy as Markdown". */
  markdown: () => string;
}

/**
 * What can be done to the issue, ordered by how often it is done.
 *
 * The two verbs of triage -- resolve and archive -- are split buttons: the
 * common form one click away, its variants behind the chevron. Two toggles
 * that only change the reader's own relationship to the issue sit as icons.
 * Everything else goes in ⋯, which is where this bar grows: a new action is
 * a new row there, not a new button here. Every action has a key.
 */
export function IssueActionBar({
  issue,
  projectId,
  me,
  extra,
  chooseRelease,
  markdown,
}: IssueActionBarProps) {
  const t = useTranslations('issues');
  const toastFailure = useToastFailure();
  const router = useRouter();
  const { copy } = useCopy();
  const { isPending, update, bookmark, subscribe, canUpdate, canDelete } =
    useIssueChange(projectId, issue);
  const [deleting, setDeleting] = useState(false);
  // The callbacks go on `mutate`: here they would replace the factory's
  // `onSuccess`, which drops the deleted issue from the cache.
  const remove = useMutation(issueMutations.delete(projectId));

  const resolved = issue.status === 'resolved';
  const archived = issue.status === 'ignored';
  const feedback = issue.issue_category === 'feedback';

  const resolve = () =>
    update({ status: resolved ? 'unresolved' : 'resolved' });
  // A feedback is spam, archived for good; an issue until it escalates.
  const archive = () =>
    update(feedback ? toggleSpam(issue.status) : toggleArchive(issue.status));
  const copyLink = () => copy(window.location.href, t('detail.linkCopied'));
  const copyMarkdown = () => copy(markdown(), t('detail.markdownCopied'));

  // A key pressed again before the first request settles would act on the
  // state the page still shows -- bookmarking twice instead of toggling back
  // -- so a shortcut waits for the one before it.
  const once = (action: () => void) => () => {
    if (!isPending) action();
  };
  useShortcuts({
    ...(canUpdate
      ? {
          r: once(resolve),
          e: once(archive),
          i: once(() => update({ assigned_to: me })),
        }
      : {}),
    b: once(bookmark),
    C: copyLink,
    m: copyMarkdown,
  });

  const overflow: MenuAction[] = [
    {
      id: 'bookmark',
      label: issue.is_bookmarked
        ? t('actions.removeBookmark')
        : t('actions.bookmark'),
      icon: StarIcon,
      shortcut: 'B',
      // A toggle chosen again before the first settles would send the same
      // value twice instead of toggling back, as the shortcuts already avoid.
      disabled: isPending,
      onSelect: bookmark,
    },
    {
      id: 'subscribe',
      label: issue.is_subscribed
        ? t('actions.unsubscribe')
        : t('actions.subscribe'),
      icon: NotificationIcon,
      disabled: isPending,
      onSelect: subscribe,
    },
    {
      separated: true,
      id: 'link',
      label: t('detail.copyLink'),
      icon: LinkIcon,
      shortcut: '⇧C',
      onSelect: copyLink,
    },
    {
      id: 'markdown',
      label: t('detail.copyMarkdown'),
      icon: CopyMarkdownIcon,
      shortcut: 'M',
      onSelect: copyMarkdown,
    },
    {
      id: 'id',
      label: t('table.copyId'),
      icon: CopyIcon,
      onSelect: () => copy(issue.short_id, t('table.copied')),
    },
    ...(canUpdate
      ? [
          {
            id: 'assign-me',
            label: t('table.assignToMe'),
            shortcut: 'I',
            separated: true,
            disabled: isPending || issue.assigned_to === me,
            onSelect: () => update({ assigned_to: me }),
          },
        ]
      : []),
    ...(canDelete
      ? [
          {
            id: 'delete',
            label: t('actions.deleteIssue'),
            icon: DeleteIcon,
            tone: 'danger' as const,
            separated: true,
            onSelect: () => setDeleting(true),
          },
        ]
      : []),
  ];

  return (
    // Keep triage together and let long lists of linked issues wrap below it.
    // Leave room for the issue title when the header shares a row.
    <div className="flex w-full flex-wrap items-center gap-2 @4xl:w-auto @4xl:max-w-2/3">
      {canUpdate ? (
        <TriageButtons
          resolved={resolved}
          archived={archived}
          feedback={feedback}
          isPending={isPending}
          resolve={resolve}
          archive={archive}
          archiveWith={update}
          resolveInNextRelease={() =>
            update({ status: 'resolvedInNextRelease' })
          }
          resolveInCurrentRelease={() =>
            update({
              status: 'resolved',
              statusDetails: { inRelease: 'latest' },
            })
          }
          chooseRelease={chooseRelease}
        />
      ) : null}

      <span
        aria-hidden="true"
        className="mx-1 hidden h-5 w-px bg-border-divider @4xl:block"
      />

      {/* The toggles are icons where there is room and rows of ⋯ where there
          is not: on a phone two more icons would push ⋯ off the row. */}
      <div className="ms-auto flex max-w-full items-start gap-1 @4xl:ms-0">
        <Tooltip
          content={
            issue.is_bookmarked
              ? t('actions.removeBookmark')
              : t('actions.bookmark')
          }
        >
          <Button
            variant="ghost"
            icon={StarIcon}
            className="hidden @md:inline-flex"
            selected={issue.is_bookmarked ?? false}
            disabled={isPending}
            aria-label={t('actions.bookmark')}
            onClick={bookmark}
          />
        </Tooltip>
        <Tooltip
          content={
            issue.is_subscribed
              ? t('actions.unsubscribe')
              : t('actions.subscribe')
          }
        >
          <Button
            variant="ghost"
            icon={NotificationIcon}
            className="hidden @md:inline-flex"
            selected={issue.is_subscribed ?? false}
            disabled={isPending}
            aria-label={t('actions.subscribe')}
            onClick={subscribe}
          />
        </Tooltip>

        <Tooltip content={t('detail.copyMarkdown')}>
          <Button
            variant="ghost"
            icon={CopyMarkdownIcon}
            className="hidden @md:inline-flex"
            aria-label={t('detail.copyMarkdown')}
            onClick={copyMarkdown}
          />
        </Tooltip>

        {extra}

        <Menu
          align="end"
          actions={overflow}
          trigger={
            <Button
              variant="ghost"
              icon={MoreIcon}
              aria-label={t('issueActionsLabel')}
            />
          }
        />
      </div>

      <DeleteIssuesDialog
        open={deleting}
        onOpenChange={setDeleting}
        count={1}
        isPending={remove.isPending}
        // `mutateAsync`, not `mutate`'s callbacks: the delete's invalidation
        // can refetch this page's event into a 404 first, which unmounts this
        // component, and Query drops a per-call `onSuccess` once its observer
        // is gone, leaving the reader on "Page not found".
        onConfirm={() =>
          remove.mutateAsync(issue.id).then(
            () => {
              setDeleting(false);
              router.push(`/projects/${projectId}/issues`);
            },
            (error) => toastFailure(t('toasts.deleteOneFailed'), error),
          )
        }
      />
    </div>
  );
}

/** The two verbs of triage, for a reader who may triage (`issues:update`). */
function TriageButtons({
  resolved,
  archived,
  feedback,
  isPending,
  resolve,
  archive,
  archiveWith,
  resolveInNextRelease,
  resolveInCurrentRelease,
  chooseRelease,
}: {
  resolved: boolean;
  archived: boolean;
  feedback: boolean;
  isPending: boolean;
  resolve: () => void;
  archive: () => void;
  archiveWith: (change: ArchiveChange) => void;
  resolveInNextRelease: () => void;
  resolveInCurrentRelease: () => void;
  chooseRelease?: () => void;
}) {
  const t = useTranslations('issues');
  return (
    <div className="flex items-center gap-2">
      {resolved ? (
        <Button
          variant="secondary"
          icon={UnresolveIcon}
          disabled={isPending}
          onClick={resolve}
          shortcut="R"
        >
          {t('actions.unresolve')}
        </Button>
      ) : (
        <SplitButton
          icon={ResolveIcon}
          onClick={resolve}
          disabled={isPending}
          menuLabel={t('moreResolveOptions')}
          actions={[
            {
              id: 'resolve',
              label: t('actions.resolve'),
              shortcut: 'R',
              onSelect: resolve,
            },
            {
              id: 'next-release',
              label: t('actions.resolveInNextRelease'),
              onSelect: resolveInNextRelease,
            },
            {
              id: 'current-release',
              label: t('actions.resolveInCurrentRelease'),
              onSelect: resolveInCurrentRelease,
            },
            ...(chooseRelease
              ? [
                  {
                    id: 'another-release',
                    label: t('actions.resolveInAnotherRelease'),
                    onSelect: chooseRelease,
                  },
                ]
              : []),
          ]}
        >
          {t('actions.resolve')}
        </SplitButton>
      )}

      {feedback || archived ? (
        <Button
          variant="secondary"
          icon={MuteIcon}
          disabled={isPending}
          onClick={archive}
          shortcut="E"
        >
          {feedback
            ? archived
              ? t('actions.moveToInbox')
              : t('actions.markSpam')
            : t('actions.unarchive')}
        </Button>
      ) : (
        <SplitButton
          variant="secondary"
          icon={MuteIcon}
          onClick={archive}
          disabled={isPending}
          menuLabel={t('archiveMenu.label')}
          actions={archiveActions(t, archiveWith)}
        >
          {t('actions.archive')}
        </SplitButton>
      )}
    </div>
  );
}

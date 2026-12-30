import type { IssueLink } from '@rustrak/client';
import {
  Button,
  Dialog,
  DialogBody,
  DialogFooter,
  DialogHeader,
  Field,
  FieldLabel,
  Input,
  LinkIcon,
  Menu,
  type MenuAction,
  NewIcon,
  Spinner,
  Textarea,
  UnlinkIcon,
} from '@rustrak/ui';
import { useMutation, useQuery } from '@tanstack/react-query';
import { useState } from 'react';
import { repositoryMutations } from '@/features/repository/api/mutations';
import { repositoryQueries } from '@/features/repository/api/queries';
import { parseLabels } from '@/features/repository/lib/labels';
import {
  type CreateIssue,
  type IssueDraft,
  type Provider,
  providerName,
} from '@/features/repository/model/provider';
import type { ApiError } from '@/shared/api/query';
import { useTranslations } from '@/shared/i18n/use-translations';
import { describeError } from '@/shared/lib/error-copy';
import { cn } from '@/shared/lib/utils';
import { GitHubMark } from '@/shared/ui/components/github-mark';
import { GitLabMark } from '@/shared/ui/components/gitlab-mark';
import { useToastFailure } from '@/shared/ui/hooks/use-toast-failure';

interface RepositoryIssueButtonProps {
  provider: Provider;
  readOnly?: boolean;
  projectId: number;
  issueId: string;
  links: IssueLink[];
  /** False once the project's repository is gone: links stay, new ones can't. */
  canLink?: boolean;
}

/**
 * The issue's way to the repository, in the toolbar beside resolve and archive. Each
 * linked issue is a chip that opens it; the menu creates or links another.
 */
export function RepositoryIssueButton({
  provider,
  readOnly,
  projectId,
  issueId,
  links,
  canLink = true,
}: RepositoryIssueButtonProps) {
  const Mark = provider === 'gitlab' ? GitLabMark : GitHubMark;
  const t = useTranslations('github');
  const toastFailure = useToastFailure();
  const gitlab = useTranslations('gitlab');
  const multiple =
    provider === 'gitlab' &&
    new Set(links.map((l) => l.repo_full_name)).size > 1;
  const [linking, setLinking] = useState(false);
  const [creating, setCreating] = useState(false);
  const [reference, setReference] = useState('');
  const failed = (failure: string) => (error: ApiError) =>
    toastFailure(failure, error);
  const create = useMutation({
    ...repositoryMutations(provider).createIssue(projectId, issueId),
    onError: failed(
      t('issue.createFailed', { provider: providerName[provider] }),
    ),
  });
  const linkIssue = useMutation({
    ...repositoryMutations(provider).linkIssue(projectId, issueId),
    onError: failed(
      t('issue.linkFailed', { provider: providerName[provider] }),
    ),
  });
  const unlink = useMutation({
    ...repositoryMutations(provider).unlinkIssue(projectId, issueId),
    onError: failed(
      t('issue.unlinkFailed', { provider: providerName[provider] }),
    ),
  });
  const isPending = create.isPending || linkIssue.isPending || unlink.isPending;

  const actions: MenuAction[] = [
    ...(canLink
      ? [
          {
            id: 'create',
            label: t('issue.create', { provider: providerName[provider] }),
            icon: NewIcon,
            onSelect: () => setCreating(true),
          },
          {
            id: 'link',
            label: t('issue.link'),
            icon: LinkIcon,
            onSelect: () => setLinking(true),
          },
        ]
      : []),
    ...links.map((link, index) => ({
      id: `unlink-${link.id}`,
      label: multiple
        ? gitlab('unlink', { name: link.repo_full_name, number: link.number })
        : t('issue.unlink', { number: link.number }),
      icon: UnlinkIcon,
      separated: canLink && index === 0,
      onSelect: () => unlink.mutate(link.id),
    })),
  ];

  return (
    <div className="flex min-w-0 flex-wrap items-center gap-1.5">
      {links.map((link) => (
        <Button
          key={link.id}
          size="sm"
          render={
            <a
              href={link.url}
              target="_blank"
              rel="noreferrer"
              title={`${link.repo_full_name}#${link.number} · ${link.title} · ${
                link.state === 'closed' ? t('issue.closed') : t('issue.open')
              }`}
            />
          }
        >
          <Mark className="size-3.5" />
          {multiple && (
            <span className="max-w-32 truncate">{link.repo_full_name}</span>
          )}
          #{link.number}
          <span
            className={cn(
              'size-1.5 rounded-full',
              link.state === 'closed' ? 'bg-fg-subtle' : 'bg-success',
            )}
          />
        </Button>
      ))}

      {!readOnly && (
        <Menu
          trigger={
            <Button
              size="sm"
              menu
              loading={isPending}
              aria-label={t('issue.menu', { provider: providerName[provider] })}
            >
              {links.length === 0 ? (
                <>
                  {!isPending && <Mark className="size-3.5" />}
                  {providerName[provider]}
                </>
              ) : undefined}
            </Button>
          }
          actions={actions}
        />
      )}

      <Dialog open={creating} onOpenChange={setCreating} size="lg">
        <DialogHeader
          title={t('issue.createTitle', { provider: providerName[provider] })}
          description={t('issue.createDescription', {
            provider: providerName[provider],
          })}
        />
        {creating && (
          <CreateIssueDraft
            provider={provider}
            projectId={projectId}
            issueId={issueId}
            isPending={isPending}
            onSubmit={(input) =>
              create.mutate(input, { onSuccess: () => setCreating(false) })
            }
          />
        )}
      </Dialog>

      <Dialog open={linking} onOpenChange={setLinking} size="md">
        <form
          className="flex min-h-0 flex-col"
          onSubmit={(e) => {
            e.preventDefault();
            linkIssue.mutate(reference.trim(), {
              onSuccess: () => {
                setLinking(false);
                setReference('');
              },
            });
          }}
        >
          <DialogHeader
            title={t('issue.linkTitle', { provider: providerName[provider] })}
            description={
              provider === 'gitlab'
                ? gitlab('linkHelp')
                : t('issue.linkDescription', {
                    provider: providerName[provider],
                  })
            }
          />
          <DialogBody>
            <Input
              autoFocus
              value={reference}
              onChange={(e) => setReference(e.target.value)}
              placeholder="#123"
              aria-label={t('issue.linkTitle', {
                provider: providerName[provider],
              })}
            />
          </DialogBody>
          <DialogFooter>
            <Button
              type="submit"
              variant="primary"
              disabled={isPending || !reference.trim()}
            >
              {t('issue.linkSubmit')}
            </Button>
          </DialogFooter>
        </form>
      </Dialog>
    </div>
  );
}

/** Reads the draft the server would send, then lets the reader edit it. */
function CreateIssueDraft({
  provider,
  projectId,
  issueId,
  isPending,
  onSubmit,
}: {
  provider: Provider;
  projectId: number;
  issueId: string;
  isPending: boolean;
  onSubmit: (input: CreateIssue) => void;
}) {
  const tAll = useTranslations();
  const draft = useQuery(repositoryQueries(provider).draft(projectId, issueId));
  if (draft.isError) {
    return (
      <DialogBody>
        <p className="text-danger-fg text-meta">
          {describeError(draft.error.error, tAll)}
        </p>
      </DialogBody>
    );
  }
  if (!draft.data) {
    return (
      <DialogBody className="flex justify-center">
        <Spinner />
      </DialogBody>
    );
  }
  return (
    <CreateIssueForm
      provider={provider}
      draft={draft.data}
      isPending={isPending}
      onSubmit={onSubmit}
    />
  );
}

function CreateIssueForm({
  provider,
  draft,
  isPending,
  onSubmit,
}: {
  provider: Provider;
  draft: IssueDraft;
  isPending: boolean;
  onSubmit: (input: CreateIssue) => void;
}) {
  const t = useTranslations('github');
  // Starts from the draft and is the reader's from then on.
  // react-doctor-disable-next-line react-doctor/no-derived-useState
  const [title, setTitle] = useState(draft.title);
  // react-doctor-disable-next-line react-doctor/no-derived-useState
  const [body, setBody] = useState(draft.body);
  // react-doctor-disable-next-line react-doctor/no-derived-useState
  const [labels, setLabels] = useState(() => draft.labels.join(', '));
  // react-doctor-disable-next-line react-doctor/no-derived-useState
  const [assignee, setAssignee] = useState(draft.assignee ?? '');
  return (
    <form
      className="flex min-h-0 flex-col"
      onSubmit={(e) => {
        e.preventDefault();
        onSubmit({
          title,
          body,
          labels: parseLabels(labels),
          assignee: assignee.trim(),
        });
      }}
    >
      <DialogBody className="flex flex-col gap-4">
        <Field>
          <FieldLabel>{t('issue.titleField')}</FieldLabel>
          <Input
            autoFocus
            value={title}
            onChange={(e) => setTitle(e.target.value)}
          />
        </Field>
        <Field>
          <FieldLabel>{t('issue.bodyField')}</FieldLabel>
          <Textarea
            className="max-h-80 font-mono text-code"
            value={body}
            onChange={(e) => setBody(e.target.value)}
          />
        </Field>
        <Field>
          <FieldLabel>{t('issue.labelsField')}</FieldLabel>
          <Input
            value={labels}
            placeholder="bug, rustrak"
            onChange={(e) => setLabels(e.target.value)}
          />
        </Field>
        <Field>
          <FieldLabel>
            {t('issue.assigneeField', { provider: providerName[provider] })}
          </FieldLabel>
          {/* Allow a username even if the suggestion list fails to load. */}
          <Input
            list={provider + '-issue-assignees'}
            value={assignee}
            placeholder={provider === 'gitlab' ? 'username' : 'octocat'}
            onChange={(e) => setAssignee(e.target.value)}
          />
          <datalist id={provider + '-issue-assignees'}>
            {(draft.assignees ?? []).map((login) => (
              <option key={login} value={login} />
            ))}
          </datalist>
        </Field>
      </DialogBody>
      <DialogFooter>
        <Button
          type="submit"
          variant="primary"
          disabled={isPending || !title.trim()}
        >
          {t('issue.createSubmit')}
        </Button>
      </DialogFooter>
    </form>
  );
}

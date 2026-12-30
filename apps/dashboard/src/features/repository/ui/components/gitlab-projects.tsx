import type {
  AuthorizedGitLabProject,
  GitLabStatus,
  UpdateGitLab,
} from '@rustrak/client';
import {
  Button,
  CloseIcon,
  confirm,
  Dialog,
  DialogBody,
  DialogFooter,
  DialogHeader,
  EditIcon,
  Field,
  FieldLabel,
  Input,
  NewIcon,
  SettingRow,
  SettingSection,
  SettingsListItem,
} from '@rustrak/ui';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import { useState } from 'react';
import { toast } from 'sonner';
import { gitlabMutations } from '@/features/repository/api/mutations';
import { gitlabQueries } from '@/features/repository/api/queries';
import { credentialChange } from '@/features/repository/lib/gitlab-credentials';
import { useTranslations } from '@/shared/i18n/use-translations';
import { GitLabMark } from '@/shared/ui/components/gitlab-mark';
import { useToastFailure } from '@/shared/ui/hooks/use-toast-failure';

type Edit = 'token' | 'add' | AuthorizedGitLabProject;
const pageSize = 10;

/** Keep the version the editor opened with, including during confirmation. */
export function GitLabProjects({
  status,
  canUpdate,
}: {
  status: GitLabStatus;
  canUpdate: boolean;
}) {
  const t = useTranslations('gitlab');
  const common = useTranslations('github');
  const failure = useToastFailure();
  const client = useQueryClient();
  const [edit, setEdit] = useState<Edit | null>(null);
  const [checking, setChecking] = useState(false);
  const [filter, setFilter] = useState('');
  const [limit, setLimit] = useState(pageSize);
  const query = filter.trim().toLowerCase();
  const projects = status.projects.filter(
    (p) =>
      p.full_name.toLowerCase().includes(query) ||
      String(p.project_id).includes(query),
  );
  const update = useMutation({
    ...gitlabMutations.update(),
    onSuccess: () => {
      setEdit(null);
      toast.success(t('saved'));
    },
    onError: (error) => {
      if (error.error.kind === 'conflict') {
        setEdit(null);
        toast.error(t('stale'));
      } else failure(t('failed'), error);
    },
  });
  const submit = (input: Omit<UpdateGitLab, 'version'>) => {
    update.mutate(
      { ...input, version: status.version },
      { onSettled: () => update.reset() },
    );
  };
  const remove = async (projectId: number) => {
    // Linking an issue changes the impact without editing the credentials.
    // Read the latest counts before asking, even inside the cache's stale time.
    setChecking(true);
    const latest = await client
      .query({ ...gitlabQueries.status(), staleTime: 0 })
      .catch(() => null);
    setChecking(false);
    if (!latest) {
      toast.error(t('failed'));
      return;
    }
    const p = latest.projects.find(
      (project) => project.project_id === projectId,
    );
    if (!p || latest.version !== status.version) {
      toast.error(t('stale'));
      return;
    }
    if (
      await confirm({
        title: t('remove'),
        description: t('impact', {
          name: p.full_name,
          id: p.project_id,
          bindings: p.primary_bindings,
          links: p.affected_links,
        }),
        tone: 'danger',
        confirmLabel: t('remove'),
        cancelLabel: common('cancel'),
      })
    )
      submit({ remove_project_id: p.project_id });
  };
  const busy = checking || update.isPending;
  return (
    <>
      <SettingSection
        title={t('authorized')}
        actions={
          canUpdate && (
            <Button
              icon={NewIcon}
              variant="secondary"
              disabled={busy}
              onClick={() => setEdit('add')}
            >
              {t('add')}
            </Button>
          )
        }
      >
        <SettingRow title={t('token')} description={t('configured')}>
          {canUpdate && (
            <Button
              variant="secondary"
              disabled={busy}
              onClick={() => setEdit('token')}
            >
              {t('replaceToken')}
            </Button>
          )}
        </SettingRow>
        {status.projects.length > pageSize && (
          <div className="px-5 py-3">
            <Input
              type="search"
              placeholder={t('filter')}
              aria-label={t('filter')}
              value={filter}
              onChange={(e) => {
                setFilter(e.target.value);
                setLimit(pageSize);
              }}
            />
          </div>
        )}
        {projects.slice(0, limit).map((p) => (
          <SettingsListItem
            key={p.project_id}
            leading={<GitLabMark className="size-4" />}
            title={
              <span title={p.full_name}>{p.full_name || t('refresh')}</span>
            }
            description={t('project') + ' ' + p.project_id}
            meta={t('configured')}
            actions={
              canUpdate && (
                <>
                  <Button
                    disabled={busy}
                    icon={EditIcon}
                    title={t('replaceKey')}
                    aria-label={t('replaceKey') + ' #' + p.project_id}
                    onClick={() => setEdit(p)}
                  />
                  <Button
                    disabled={busy}
                    icon={CloseIcon}
                    title={t('remove')}
                    aria-label={t('remove') + ' #' + p.project_id}
                    onClick={() => remove(p.project_id)}
                  />
                </>
              )
            }
          />
        ))}
        {projects.length === 0 && (
          <div className="px-5 py-3 text-hint text-fg-subtle">
            {common('repository.noRepositories')}
          </div>
        )}
        {projects.length > limit && (
          <div className="flex justify-center py-3">
            <Button onClick={() => setLimit(limit + pageSize)}>
              {t('more')}
            </Button>
          </div>
        )}
      </SettingSection>
      {canUpdate && (
        <Dialog
          open={edit !== null}
          onOpenChange={(open) => {
            if (!open && !busy) setEdit(null);
          }}
          size="md"
        >
          {edit !== null && (
            <CredentialsForm
              edit={edit}
              existing={status.project_ids}
              busy={busy}
              submit={submit}
              cancel={() => setEdit(null)}
            />
          )}
        </Dialog>
      )}
    </>
  );
}

function CredentialsForm({
  edit,
  existing,
  busy,
  submit,
  cancel,
}: {
  edit: Edit;
  existing: number[];
  busy: boolean;
  submit: (input: Omit<UpdateGitLab, 'version'>) => void;
  cancel: () => void;
}) {
  const t = useTranslations('gitlab');
  const common = useTranslations('github');
  const adding = edit === 'add';
  const account = edit === 'token';
  const project = typeof edit === 'object' ? edit : null;
  return (
    <form
      autoComplete="off"
      onSubmit={(e) => {
        e.preventDefault();
        if (busy) return;
        const data = new FormData(e.currentTarget);
        const change = credentialChange(
          typeof edit === 'object' ? edit.project_id : edit,
          String(data.get('credential') ?? ''),
          Number(data.get('projectId')),
          existing,
        );
        if (change === 'duplicate') {
          toast.error(t('duplicate'));
          return;
        }
        if (!change) {
          if (!adding) cancel();
          return;
        }
        submit(change);
        const field = e.currentTarget.elements.namedItem('credential');
        if (field instanceof HTMLInputElement) field.value = '';
      }}
    >
      <DialogHeader
        title={
          adding ? t('add') : account ? t('replaceToken') : t('replaceKey')
        }
        description={
          adding ? t('instructions') : account ? t('tokenOrder') : t('keyOrder')
        }
      />
      <DialogBody className="flex flex-col gap-4">
        {project && (
          <p className="break-all text-value">
            {project.full_name} · #{project.project_id}
          </p>
        )}
        {adding && (
          <Field>
            <FieldLabel>{t('project')}</FieldLabel>
            <Input
              name="projectId"
              type="number"
              min={1}
              max={Number.MAX_SAFE_INTEGER}
              required
              autoFocus
            />
          </Field>
        )}
        <Field>
          <FieldLabel>{account ? t('token') : t('signing')}</FieldLabel>
          <Input
            autoFocus={!adding}
            name="credential"
            type="password"
            autoComplete="new-password"
            required={adding}
            placeholder={adding ? 'whsec_…' : '••••••••'}
          />
        </Field>
        {!adding && <p className="text-hint text-fg-subtle">{t('keep')}</p>}
      </DialogBody>
      <DialogFooter>
        <Button type="button" disabled={busy} onClick={() => cancel()}>
          {common('cancel')}
        </Button>
        <Button type="submit" variant="primary" loading={busy}>
          {adding ? t('add') : common('save')}
        </Button>
      </DialogFooter>
    </form>
  );
}

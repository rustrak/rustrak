import type { GitLabStatus } from '@rustrak/client';
import {
  Button,
  CloseIcon,
  confirm,
  Input,
  NewIcon,
  SettingRow,
  SettingSection,
} from '@rustrak/ui';
import { useMutation } from '@tanstack/react-query';
import { type ReactNode, useState } from 'react';
import { toast } from 'sonner';
import { gitlabMutations } from '@/features/repository/api/mutations';
import { GitLabProjects } from '@/features/repository/ui/components/gitlab-projects';
import { IssueTemplateFields } from '@/features/repository/ui/components/issue-template-fields';
import { useRelativeTime } from '@/shared/i18n/use-now';
import { useTranslations } from '@/shared/i18n/use-translations';
import { usePermissionsLater } from '@/shared/ui/hooks/use-permissions';
import { useToastFailure } from '@/shared/ui/hooks/use-toast-failure';

export function GitLabIntegration({
  status,
  login,
}: {
  status: GitLabStatus;
  login: ReactNode;
}) {
  const t = useTranslations('gitlab');
  const common = useTranslations('github');
  const relative = useRelativeTime();
  const canUpdate = usePermissionsLater().can('gitlab', 'update');
  const failure = useToastFailure();
  const test = useMutation({
    ...gitlabMutations.test(),
    onSuccess: () => toast.success(t('verified')),
    onError: (e) => failure(t('failed'), e),
  });
  const remove = useMutation({
    ...gitlabMutations.disconnect(),
    onError: (e) => failure(t('failed'), e),
  });
  const save = useMutation({
    ...gitlabMutations.setIssueTemplate(),
    onError: (e) => failure(common('template.saveFailed'), e),
  });
  const disconnect = async () => {
    if (
      await confirm({
        title: t('disconnect'),
        description: t('forget'),
        tone: 'danger',
        confirmLabel: t('disconnect'),
        cancelLabel: common('cancel'),
      })
    )
      remove.mutate();
  };
  return (
    <>
      <SettingSection
        title={common('section.title')}
        description={t('instructions')}
      >
        <SettingRow
          title={common('connection.webhooks')}
          description={
            status.last_webhook_at
              ? common('connection.lastWebhook', {
                  when: relative(new Date(status.last_webhook_at)),
                })
              : common('connection.noWebhook')
          }
        >
          <code className="break-all font-mono text-mono">
            {status.webhook_url}
          </code>
        </SettingRow>
        {status.web_url ? (
          <SettingRow
            title={status.web_url}
            description={'@' + status.username}
          >
            {canUpdate && (
              <Button
                variant="secondary"
                loading={test.isPending}
                onClick={() => test.mutate()}
              >
                {t('test')}
              </Button>
            )}
          </SettingRow>
        ) : (
          canUpdate && <Connect />
        )}
      </SettingSection>
      {status.web_url && (
        <GitLabProjects
          key={status.version}
          status={status}
          canUpdate={canUpdate}
        />
      )}
      {login}
      {status.web_url && (
        <>
          <SettingSection
            title={common('template.section', { provider: 'GitLab' })}
            description={common('template.instanceDescription', {
              provider: 'GitLab',
            })}
          >
            <IssueTemplateFields
              provider="gitlab"
              key={JSON.stringify(status.issue_template)}
              saved={status.issue_template}
              disabled={!canUpdate || save.isPending}
              onSave={(v) => save.mutate(v)}
            />
          </SettingSection>
          {canUpdate && (
            <SettingSection title={common('repository.danger')} destructive>
              <SettingRow title={t('disconnect')} description={t('forget')}>
                <Button
                  variant="danger"
                  loading={remove.isPending}
                  onClick={disconnect}
                >
                  {t('disconnect')}
                </Button>
              </SettingRow>
            </SettingSection>
          )}
        </>
      )}
    </>
  );
}

function Connect() {
  const t = useTranslations('gitlab');
  const failure = useToastFailure();
  const [rows, setRows] = useState([0]);
  const connect = useMutation({
    ...gitlabMutations.connect(),
    onError: (e) => failure(t('failed'), e),
  });
  return (
    <form
      autoComplete="off"
      onSubmit={(e) => {
        e.preventDefault();
        const fields = new FormData(e.currentTarget);
        const get = (key: string) => String(fields.get(key) ?? '').trim();
        connect.mutate(
          {
            web_url: get('url'),
            access_token: get('token'),
            projects: rows.map((key) => ({
              project_id: Number(get('id' + key)),
              signing_token: get('key' + key),
            })),
          },
          { onSettled: () => connect.reset() },
        );
      }}
    >
      <SettingRow title={t('url')} htmlFor="gitlab-url">
        <Input
          id="gitlab-url"
          type="url"
          name="url"
          required
          defaultValue="https://gitlab.com"
        />
      </SettingRow>
      <SettingRow
        title={t('token')}
        description={t('access')}
        htmlFor="gitlab-token"
      >
        <Input
          id="gitlab-token"
          name="token"
          type="password"
          autoComplete="new-password"
          required
        />
      </SettingRow>
      {rows.map((key) => (
        <SettingRow
          key={key}
          title={t('project')}
          description={t('signing')}
          htmlFor={'project' + key}
        >
          <div className="flex flex-wrap items-center gap-2">
            <Input
              id={'project' + key}
              type="number"
              min={1}
              name={'id' + key}
              placeholder={t('project')}
              required
              boxClassName="w-32"
            />
            <Input
              name={'key' + key}
              aria-label={t('signing')}
              type="password"
              autoComplete="new-password"
              placeholder="whsec_…"
              required
              boxClassName="min-w-36 flex-1"
            />
            {rows.length > 1 && (
              <Button
                type="button"
                icon={CloseIcon}
                aria-label={t('remove')}
                onClick={() => setRows(rows.filter((i) => i !== key))}
              />
            )}
          </div>
        </SettingRow>
      ))}
      <div className="flex flex-wrap justify-end gap-2 px-5 py-3">
        <Button
          type="button"
          variant="secondary"
          icon={NewIcon}
          disabled={rows.length >= 100}
          onClick={() => setRows([...rows, Math.max(...rows) + 1])}
        >
          {t('add')}
        </Button>
        <Button type="submit" variant="primary" loading={connect.isPending}>
          {t('connect')}
        </Button>
      </div>
    </form>
  );
}

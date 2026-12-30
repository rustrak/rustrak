import type { ConnectGitea, GiteaStatus } from '@rustrak/client';
import {
  Button,
  CopyIcon,
  confirm,
  Input,
  SelectedIcon,
  SettingRow,
  SettingSection,
} from '@rustrak/ui';
import { useMutation } from '@tanstack/react-query';
import { type ReactNode, useState } from 'react';
import { toast } from 'sonner';
import { giteaMutations } from '@/features/repository/api/mutations';
import { IssueTemplateFields } from '@/features/repository/ui/components/issue-template-fields';
import { useRelativeTime } from '@/shared/i18n/use-now';
import { useTranslations } from '@/shared/i18n/use-translations';
import { useCopy } from '@/shared/ui/hooks/use-copy';
import { usePermissionsLater } from '@/shared/ui/hooks/use-permissions';
import { useToastFailure } from '@/shared/ui/hooks/use-toast-failure';

export function GiteaIntegration({
  status,
  login,
}: {
  status: GiteaStatus;
  login: ReactNode;
}) {
  const t = useTranslations('gitea');
  const common = useTranslations('github');
  const relative = useRelativeTime();
  const canUpdate = usePermissionsLater().can('gitea', 'update');
  const failure = useToastFailure();
  const failed = (e: Parameters<typeof failure>[1]) => failure(t('failed'), e);
  // Only the answer that made the secret carries it: the status never does.
  const [secret, setSecret] = useState<string | null>(null);
  const [replacing, setReplacing] = useState(false);
  const connect = useMutation({
    ...giteaMutations.connect(),
    onSuccess: (made) => {
      // Replacing the token keeps the secret, so there is none to show.
      if (made.webhook_secret) setSecret(made.webhook_secret);
      setReplacing(false);
      toast.success(t('verified'));
    },
    onError: failed,
  });
  const newSecret = useMutation({
    ...giteaMutations.newWebhookSecret(),
    onSuccess: (made) => setSecret(made.webhook_secret),
    onError: failed,
  });
  const test = useMutation({
    ...giteaMutations.test(),
    onSuccess: () => toast.success(t('verified')),
    onError: failed,
  });
  const remove = useMutation({
    ...giteaMutations.disconnect(),
    onSuccess: () => setSecret(null),
    onError: failed,
  });
  const save = useMutation({
    ...giteaMutations.setIssueTemplate(),
    onError: (e) => failure(common('template.saveFailed'), e),
  });
  const ask = (title: string, description: string) =>
    confirm({
      title,
      description,
      tone: 'danger',
      confirmLabel: title,
      cancelLabel: common('cancel'),
    });
  const submit = (body: ConnectGitea) =>
    // The token must not stay in the mutation once it is sent.
    connect.mutate(body, { onSettled: () => connect.reset() });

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
        {status.web_url && canUpdate && (
          <SettingRow
            title={t('secret')}
            description={secret ? t('secretOnce') : t('secretKept')}
          >
            {secret ? (
              <Secret value={secret} />
            ) : (
              <Button
                variant="secondary"
                loading={newSecret.isPending}
                onClick={async () => {
                  if (await ask(t('newSecret'), t('rotate')))
                    newSecret.mutate();
                }}
              >
                {t('newSecret')}
              </Button>
            )}
          </SettingRow>
        )}
        {status.web_url ? (
          <SettingRow
            title={status.web_url}
            description={'@' + status.username}
          >
            {canUpdate && (
              <div className="flex flex-wrap gap-2">
                <Button
                  variant="secondary"
                  onClick={() => setReplacing(!replacing)}
                >
                  {t('replaceToken')}
                </Button>
                <Button
                  variant="secondary"
                  loading={test.isPending}
                  onClick={() => test.mutate()}
                >
                  {t('test')}
                </Button>
              </div>
            )}
          </SettingRow>
        ) : null}
        {canUpdate && (!status.web_url || replacing) && (
          <Credentials
            url={status.web_url}
            pending={connect.isPending}
            onSubmit={submit}
          />
        )}
      </SettingSection>
      {login}
      {status.web_url && (
        <>
          <SettingSection
            title={common('template.section', { provider: 'Gitea' })}
            description={common('template.instanceDescription', {
              provider: 'Gitea',
            })}
          >
            <IssueTemplateFields
              provider="gitea"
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
                  onClick={async () => {
                    if (await ask(t('disconnect'), t('forget')))
                      remove.mutate();
                  }}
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

function Secret({ value }: { value: string }) {
  const t = useTranslations('gitea');
  const { copied, copy } = useCopy();
  return (
    <div className="flex items-center gap-2">
      <code className="break-all font-mono text-mono">{value}</code>
      <Button
        variant="ghost"
        size="sm"
        icon={copied ? SelectedIcon : CopyIcon}
        aria-label={t('copySecret')}
        onClick={() => copy(value)}
      />
    </div>
  );
}

/** The instance and its token; only the token once it is connected. */
function Credentials({
  url,
  pending,
  onSubmit,
}: {
  url: string | null;
  pending: boolean;
  onSubmit: (body: ConnectGitea) => void;
}) {
  const t = useTranslations('gitea');
  return (
    <form
      autoComplete="off"
      onSubmit={(e) => {
        e.preventDefault();
        const fields = new FormData(e.currentTarget);
        const get = (key: string) => String(fields.get(key) ?? '').trim();
        onSubmit({ web_url: url ?? get('url'), access_token: get('token') });
      }}
    >
      {!url && (
        <SettingRow title={t('url')} htmlFor="gitea-url">
          <Input
            id="gitea-url"
            type="url"
            name="url"
            required
            placeholder="https://git.example.com"
          />
        </SettingRow>
      )}
      <SettingRow
        title={t('token')}
        description={t('access')}
        htmlFor="gitea-token"
      >
        <Input
          id="gitea-token"
          name="token"
          type="password"
          autoComplete="new-password"
          required
        />
      </SettingRow>
      <div className="flex justify-end px-5 py-3">
        <Button type="submit" variant="primary" loading={pending}>
          {url ? t('replaceToken') : t('connect')}
        </Button>
      </div>
    </form>
  );
}

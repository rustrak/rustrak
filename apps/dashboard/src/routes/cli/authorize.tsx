import { Button, SecurityIcon, Wordmark } from '@rustrak/ui';
import { useMutation, useQuery } from '@tanstack/react-query';
import { createFileRoute, redirect } from '@tanstack/react-router';
import { useState } from 'react';
import { useTranslations } from 'use-intl';
import { returnPath } from '@/shared/api/return-path';
import { session } from '@/shared/api/session';
import { AuthScreenLoading } from '../-components/auth-screen-loading';

const text = (value: unknown) => (typeof value === 'string' ? value : '');
const optional = (value: unknown) =>
  typeof value === 'string' ? value : undefined;

/**
 * `/cli/authorize`, where a `rustrak auth login --web` hands the browser over.
 *
 * Outside `_authenticated`, like the MCP consent page, so it stands on its own
 * without the dashboard's header. It guards itself: a signed-out visitor is
 * sent to sign in and brought back here, which is the whole point of the flow
 * — an SSO user already has a session and never sees a password.
 */
export const Route = createFileRoute('/cli/authorize')({
  validateSearch: (search: Record<string, unknown>) => ({
    redirect_uri: text(search.redirect_uri),
    code_challenge: text(search.code_challenge),
    state: optional(search.state),
    client_name: optional(search.client_name),
  }),
  beforeLoad: async ({ location }) => {
    const answer = await session.ensure();
    if (answer.state === 'anonymous') {
      returnPath.remember(location.href);
      throw redirect({ to: '/login' });
    }
    return { answer };
  },
  component: CliConsent,
});

interface Info {
  client_name: string;
  redirect_host: string;
  max_expiry_days: number;
}

function CliConsent() {
  const t = useTranslations('cliConsent');
  const search = Route.useSearch();
  const { answer } = Route.useRouteContext() as {
    answer?: { state: string; user?: { email?: string } };
  };
  const [readOnly, setReadOnly] = useState(true);
  const [expiresDays, setExpiresDays] = useState<number | null>(90);

  const info = useQuery<Info>({
    queryKey: ['cli-consent', search],
    queryFn: async () => {
      const params = new URLSearchParams({
        redirect_uri: search.redirect_uri,
        code_challenge: search.code_challenge,
      });
      if (search.state) params.set('state', search.state);
      if (search.client_name) params.set('client_name', search.client_name);
      const response = await fetch(`/api/cli/authorize?${params}`, {
        credentials: 'same-origin',
      });
      if (!response.ok) throw new Error('This request cannot be trusted.');
      return (await response.json()) as Info;
    },
  });

  const decide = useMutation({
    mutationFn: async (approve: boolean) => {
      const response = await fetch('/api/cli/authorize', {
        method: 'POST',
        credentials: 'same-origin',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          request: {
            redirect_uri: search.redirect_uri,
            code_challenge: search.code_challenge,
            state: search.state ?? null,
            client_name: search.client_name ?? null,
          },
          approve,
          read_only: readOnly,
          expires_days: expiresDays,
        }),
      });
      if (!response.ok) throw new Error('Could not complete the request.');
      const body = (await response.json()) as { redirect_to: string };
      window.location.assign(body.redirect_to);
    },
  });

  if (info.isPending) return <AuthScreenLoading />;
  if (info.isError) {
    return (
      <main className="mx-auto max-w-md p-8">
        <Wordmark />
        <h1 className="mt-6 text-xl font-semibold">{t('title')}</h1>
        <p className="mt-2 text-sm text-muted-foreground">
          This sign-in request cannot be trusted, so nothing was approved.
        </p>
      </main>
    );
  }

  const email = answer?.user?.email ?? '';

  return (
    <main className="mx-auto max-w-md p-8">
      <Wordmark />
      <h1 className="mt-6 text-xl font-semibold">{t('title')}</h1>
      <p className="mt-2 text-sm text-muted-foreground">
        <SecurityIcon className="mr-1 inline size-4" />
        {t('body', {
          client: info.data.client_name,
          host: info.data.redirect_host,
        })}
      </p>
      {email ? (
        <p className="mt-1 text-sm text-muted-foreground">
          {t('as', { email })}
        </p>
      ) : null}

      <fieldset className="mt-6 space-y-2">
        <legend className="text-sm font-medium">{t('scope')}</legend>
        <label className="flex items-center gap-2 text-sm">
          <input
            type="radio"
            checked={readOnly}
            onChange={() => setReadOnly(true)}
          />
          {t('readOnly')}
        </label>
        <label className="flex items-center gap-2 text-sm">
          <input
            type="radio"
            checked={!readOnly}
            onChange={() => setReadOnly(false)}
          />
          {t('fullAccess')}
        </label>
      </fieldset>

      <label className="mt-4 block text-sm">
        <span className="font-medium">{t('expiry')}</span>
        <select
          className="mt-1 w-full rounded border p-2 text-sm"
          value={expiresDays ?? 'never'}
          onChange={(event) =>
            setExpiresDays(
              event.target.value === 'never'
                ? null
                : Number(event.target.value),
            )
          }
        >
          <option value={30}>{t('days', { count: 30 })}</option>
          <option value={90}>{t('days', { count: 90 })}</option>
          <option value={365}>{t('days', { count: 365 })}</option>
          <option value="never">{t('never')}</option>
        </select>
      </label>

      <div className="mt-6 flex gap-2">
        <Button onClick={() => decide.mutate(true)} disabled={decide.isPending}>
          {t('approve')}
        </Button>
        <Button
          variant="ghost"
          onClick={() => decide.mutate(false)}
          disabled={decide.isPending}
        >
          {t('deny')}
        </Button>
      </div>
    </main>
  );
}

import { SettingsHeader, SettingsListSkeleton, Skeleton } from '@rustrak/ui';
import { noop, useQuery, useSuspenseQuery } from '@tanstack/react-query';
import { createFileRoute } from '@tanstack/react-router';
import { giteaQueries } from '@/features/repository/api/queries';
import { GiteaIntegration } from '@/features/repository/ui/components/gitea-integration';
import { RepositoryLoginCard } from '@/features/repository/ui/components/repository-login-card';
import { useTranslations } from '@/shared/i18n/use-translations';
import { GiteaMark } from '@/shared/ui/components/gitea-mark';
import { PageLoading } from '@/shared/ui/components/page-loading';
import { QueryState } from '@/shared/ui/components/query-state';
import { usePageTrail } from '@/shared/ui/hooks/use-page-trail';

/** One integration for both: Forgejo and Codeberg speak Gitea's API. */
const name = 'Gitea / Forgejo';

export const Route = createFileRoute(
  '/_authenticated/settings/integrations/gitea',
)({
  // The connection is the page; the reader's own login is a card that fills
  // in on its own.
  loader: ({ context: { queryClient } }) => {
    void queryClient.query(giteaQueries.myLogin()).catch(noop);
    void queryClient.query(giteaQueries.status()).catch(noop);
  },
  pendingComponent: GiteaIntegrationLoading,
  component: GiteaIntegrationPage,
});

/** Everything about Gitea, including which Gitea account is the reader's. */
function GiteaIntegrationPage() {
  const t = useTranslations('settings');
  const { data: status } = useSuspenseQuery(giteaQueries.status());
  const login = useQuery(giteaQueries.myLogin());
  usePageTrail([{ label: name }]);
  const loginCard = (
    <QueryState
      query={login}
      placeholder={null}
      title={t('integrations.giteaLoadFailed')}
    >
      {(data) => (
        <RepositoryLoginCard
          key={data.login}
          provider="gitea"
          login={data.login}
        />
      )}
    </QueryState>
  );

  return (
    <>
      <GiteaHeader />
      {status === null ? (
        loginCard
      ) : (
        <GiteaIntegration status={status} login={loginCard} />
      )}
    </>
  );
}

function GiteaIntegrationLoading() {
  return (
    <PageLoading>
      <GiteaHeader />
      <Skeleton className="mb-3 h-5 w-40" />
      <div className="overflow-hidden rounded-2xl border border-border-subtle bg-surface">
        <SettingsListSkeleton />
      </div>
    </PageLoading>
  );
}

/** The page's title, the same whether the connection has landed or not. */
function GiteaHeader() {
  const tGitea = useTranslations('github');
  return (
    <>
      <title>{`${name} | Rustrak`}</title>
      <SettingsHeader
        title={
          <span className="flex min-w-0 items-center gap-3">
            <span className="flex size-9 shrink-0 items-center justify-center rounded-xl border border-border-subtle text-fg">
              <GiteaMark className="size-5" />
            </span>
            {name}
          </span>
        }
        description={tGitea('connection.description')}
      />
    </>
  );
}

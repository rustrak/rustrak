import { SettingsHeader, SettingsListSkeleton, Skeleton } from '@rustrak/ui';
import { noop, useQuery, useSuspenseQuery } from '@tanstack/react-query';
import { createFileRoute } from '@tanstack/react-router';
import { gitlabQueries } from '@/features/repository/api/queries';
import { GitLabIntegration } from '@/features/repository/ui/components/gitlab-integration';
import { RepositoryLoginCard } from '@/features/repository/ui/components/repository-login-card';
import { useTranslations } from '@/shared/i18n/use-translations';
import { GitLabMark } from '@/shared/ui/components/gitlab-mark';
import { PageLoading } from '@/shared/ui/components/page-loading';
import { QueryState } from '@/shared/ui/components/query-state';
import { usePageTrail } from '@/shared/ui/hooks/use-page-trail';

export const Route = createFileRoute(
  '/_authenticated/settings/integrations/gitlab',
)({
  // The connection is the page; the reader's own login is a card that fills
  // in on its own.
  loader: ({ context: { queryClient } }) => {
    void queryClient.query(gitlabQueries.myLogin()).catch(noop);
    void queryClient.query(gitlabQueries.status()).catch(noop);
  },
  pendingComponent: GitLabIntegrationLoading,
  component: GitLabIntegrationPage,
});

/** Everything about GitLab, including which GitLab account is the reader's. */
function GitLabIntegrationPage() {
  const t = useTranslations('settings');
  const { data: status } = useSuspenseQuery(gitlabQueries.status());
  const login = useQuery(gitlabQueries.myLogin());
  usePageTrail([{ label: 'GitLab' }]);
  const loginCard = (
    <QueryState
      query={login}
      placeholder={null}
      title={t('integrations.gitlabLoadFailed')}
    >
      {(data) => (
        <RepositoryLoginCard
          key={data.login}
          provider="gitlab"
          login={data.login}
        />
      )}
    </QueryState>
  );

  return (
    <>
      <GitLabHeader />
      {status === null ? (
        loginCard
      ) : (
        <GitLabIntegration status={status} login={loginCard} />
      )}
    </>
  );
}

function GitLabIntegrationLoading() {
  return (
    <PageLoading>
      <GitLabHeader />
      <Skeleton className="mb-3 h-5 w-40" />
      <div className="overflow-hidden rounded-2xl border border-border-subtle bg-surface">
        <SettingsListSkeleton />
      </div>
    </PageLoading>
  );
}

/** The page's title, the same whether the connection has landed or not. */
function GitLabHeader() {
  const tGitLab = useTranslations('github');
  return (
    <>
      <title>GitLab | Rustrak</title>
      <SettingsHeader
        title={
          <span className="flex min-w-0 items-center gap-3">
            <span className="flex size-9 shrink-0 items-center justify-center rounded-xl border border-border-subtle text-fg">
              <GitLabMark className="size-5" />
            </span>
            GitLab
          </span>
        }
        description={tGitLab('connection.description')}
      />
    </>
  );
}

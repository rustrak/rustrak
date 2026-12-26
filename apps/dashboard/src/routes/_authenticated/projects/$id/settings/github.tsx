import {
  Button,
  SettingSection,
  SettingsHeader,
  SettingsListSkeleton,
} from '@rustrak/ui';
import { noop, useSuspenseQuery } from '@tanstack/react-query';
import { createFileRoute } from '@tanstack/react-router';
import { useDeferredValue } from 'react';
import { projectQueries } from '@/features/project/api/queries';
import { repositoryQueries } from '@/features/repository/api/queries';
import {
  type Provider,
  providerName,
} from '@/features/repository/model/provider';
import { RepositorySettings } from '@/features/repository/ui/components/repository-settings';
import { startIfAllowed } from '@/shared/api/permissions';
import { useTranslations } from '@/shared/i18n/use-translations';
import type { Permissions } from '@/shared/lib/permissions';
import { Link } from '@/shared/ui/components/link';
import { NotAuthorized } from '@/shared/ui/components/not-authorized';
import { PageLoading } from '@/shared/ui/components/page-loading';
import {
  usePermissions,
  usePermissionsLater,
} from '@/shared/ui/hooks/use-permissions';

function selectedProvider(
  permissions: Permissions,
  id: number,
  selected?: Provider,
): Provider {
  if (selected) return selected;
  return !permissions.can('project-github', 'read', id) &&
    permissions.can('project-gitlab', 'read', id)
    ? 'gitlab'
    : 'github';
}

export const Route = createFileRoute(
  '/_authenticated/projects/$id/settings/github',
)({
  validateSearch: (search: Record<string, unknown>) => ({
    provider: search.provider === 'gitlab' ? ('gitlab' as const) : undefined,
  }),
  loaderDeps: ({ search }) => ({ provider: search.provider }),
  loader: ({ context: { queryClient }, params, deps }) => {
    const id = params.id;
    for (const provider of ['github', 'gitlab'] as const) {
      const resource =
        provider === 'github' ? 'project-github' : 'project-gitlab';
      const reads = repositoryQueries(provider);
      startIfAllowed(
        queryClient,
        (p) =>
          p.can(resource, 'read', id) &&
          provider === selectedProvider(p, id, deps.provider),
        () => {
          void queryClient.query(reads.repository(id)).catch(noop);
          startIfAllowed(
            queryClient,
            (p) => p.can(resource, 'update', id),
            (p) =>
              void queryClient
                .query(
                  reads.repositories(
                    id,
                    p.can(
                      provider === 'github' ? 'github-app' : 'gitlab',
                      'read',
                    ),
                  ),
                )
                .catch(noop),
          );
        },
      );
    }
  },
  pendingComponent: RepositoryLoading,
  component: RepositoryPage,
});

function RepositoryPage() {
  const id = Route.useParams().id;
  const permissions = usePermissions();
  const hub = permissions.can('project-github', 'read', id);
  const lab = permissions.can('project-gitlab', 'read', id);
  const provider = selectedProvider(
    permissions,
    id,
    Route.useSearch().provider,
  );
  const deferred = useDeferredValue(provider);
  // Never keep a previous provider's form when access has changed.
  const content = (deferred === 'gitlab' ? lab : hub) ? deferred : provider;
  const stale = content !== provider;
  const t = useTranslations('github');
  return (
    <>
      <title>{providerName[provider]}</title>
      <SettingsHeader
        title={providerName[provider]}
        description={t('repository.subtitle')}
        actions={
          hub && lab ? (
            <div className="flex gap-2">
              {(['github', 'gitlab'] as const).map((key) => (
                <Button
                  key={key}
                  variant={provider === key ? 'primary' : 'secondary'}
                  render={
                    <Link
                      href={
                        '/projects/' +
                        id +
                        '/settings/github' +
                        (key === 'gitlab' ? '?provider=gitlab' : '')
                      }
                    />
                  }
                >
                  {providerName[key]}
                </Button>
              ))}
            </div>
          ) : null
        }
      />
      {(provider === 'gitlab' ? lab : hub) ? (
        <div
          aria-busy={stale}
          inert={stale}
          className={stale ? 'opacity-60' : undefined}
        >
          <Repository projectId={id} provider={content} />
        </div>
      ) : (
        <NotAuthorized />
      )}
    </>
  );
}

/** Separate so the repository is only read by who may read it. */
function Repository({
  projectId,
  provider,
}: {
  projectId: number;
  provider: Provider;
}) {
  const { data: project } = useSuspenseQuery(projectQueries.detail(projectId));
  const { data: repository } = useSuspenseQuery(
    repositoryQueries(provider).repository(projectId),
  );
  const canUpdate = usePermissions().can(
    provider === 'github' ? 'project-github' : 'project-gitlab',
    'update',
    projectId,
  );

  return (
    <RepositorySettings
      provider={provider}
      readOnly={!canUpdate}
      // A new repository starts from its own saved mappings.
      key={`${projectId}-${provider}-${repository?.repo_full_name ?? 'none'}`}
      projectId={project.id}
      projectSlug={project.slug}
      repository={repository}
    />
  );
}

function RepositoryLoading() {
  const t = useTranslations('github');
  const provider = selectedProvider(
    usePermissionsLater(),
    Route.useParams().id,
    Route.useSearch().provider,
  );
  return (
    <PageLoading>
      <title>{providerName[provider]}</title>
      <SettingsHeader
        title={providerName[provider]}
        description={t('repository.subtitle')}
      />
      <SettingSection title={t('repository.section')}>
        <SettingsListSkeleton rows={1} />
      </SettingSection>
    </PageLoading>
  );
}

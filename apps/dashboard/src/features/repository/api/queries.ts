import { type QueryClient, queryOptions } from '@tanstack/react-query';
import type {
  Choice,
  Provider,
  Repository,
  RepositoryIssue,
} from '@/features/repository/model/provider';
import { projectScope } from '@/shared/api/keys';
import { ApiError, orThrow } from '@/shared/api/query';
import { api } from '@/shared/api/rustrak';
export function repositoryQueries(provider: Provider) {
  const root = () => [provider] as const;
  const all = (id: number) => [...projectScope(id), provider] as const;
  return {
    root,
    all,
    /** The reader's own repository login, which maps repository users to them. */
    myLogin: () =>
      queryOptions({
        queryKey: [...root(), 'me'],
        queryFn: ({ signal }) =>
          orThrow(api()[provider].getMyLogin({ signal })),
      }),
    /** The repositories the installation can see, to pick one for a project. */
    repositories: (projectId: number, canReadConnection: boolean) =>
      queryOptions({
        queryKey: [...all(projectId), 'repositories', canReadConnection],
        queryFn: async ({ client, signal }) => {
          // A disconnected integration needs setup. A connected integration
          // with no shared repositories has a valid, empty list.
          if (canReadConnection && !(await connected(client, provider)))
            return null;
          return orThrow<Choice[]>(
            api()[provider].repositories({
              query: { project_id: projectId },
              signal,
            }),
          );
        },
      }),
    /** The project's repository, or `null` when none is set. */
    repository: (projectId: number) =>
      queryOptions({
        queryKey: [...all(projectId), 'repository'],
        queryFn: ({ signal }) =>
          orThrow<Repository | null>(
            api()[provider].getProjectRepository({
              path: { project_id: projectId },
              signal,
            }),
          ),
      }),
    /** What creating a repository issue sends, templates applied, to edit first. */
    draft: (projectId: number, issueId: string) =>
      queryOptions({
        queryKey: [...all(projectId), 'draft', issueId],
        queryFn: ({ signal }) =>
          orThrow(
            api()[provider].issueDraft({
              path: { project_id: projectId, issue_id: issueId },
              signal,
            }),
          ),
        // Read when the dialog opens, never kept: the latest event changes.
        gcTime: 0,
      }),
    issue: (projectId: number, issueId: string) =>
      queryOptions({
        queryKey: [...all(projectId), 'issue', issueId],
        queryFn: ({ signal }) =>
          orThrow<RepositoryIssue>(
            api()[provider].issue({
              path: { project_id: projectId, issue_id: issueId },
              signal,
            }),
          ),
      }),
  };
}
export const githubQueries = {
  ...repositoryQueries('github'),
  status: () =>
    queryOptions({
      queryKey: [...['github'], 'status'],
      queryFn: async ({ signal }) => {
        const result = await api().github.status({ signal });
        if (result.success) return result.data;
        if (result.error.kind === 'forbidden') return null;
        throw new ApiError(result.error);
      },
    }),
};
export const gitlabQueries = {
  ...repositoryQueries('gitlab'),
  status: () =>
    queryOptions({
      queryKey: [...['gitlab'], 'status'],
      queryFn: async ({ signal }) => {
        const result = await api().gitlab.status({ signal });
        if (result.success) return result.data;
        if (result.error.kind === 'forbidden') return null;
        throw new ApiError(result.error);
      },
    }),
};

export const giteaQueries = {
  ...repositoryQueries('gitea'),
  status: () =>
    queryOptions({
      queryKey: [...['gitea'], 'status'],
      queryFn: async ({ signal }) => {
        const result = await api().gitea.status({ signal });
        if (result.success) return result.data;
        if (result.error.kind === 'forbidden') return null;
        throw new ApiError(result.error);
      },
    }),
};

/** Project administrators can list repositories without instance access. */
async function connected(
  client: QueryClient,
  provider: Provider,
): Promise<boolean> {
  if (provider === 'github') {
    const status = await client.query(githubQueries.status());
    return status?.app !== null;
  }
  const status = await (provider === 'gitlab'
    ? client.query(gitlabQueries.status())
    : client.query(giteaQueries.status()));
  return status?.web_url !== null;
}

import type {
  ConnectGitea,
  ConnectGitLab,
  IssueTemplate,
  UpdateGitLab,
  UpdateProjectRepository,
} from '@rustrak/client';
import { mutationOptions } from '@tanstack/react-query';
import type {
  CreateIssue,
  Provider,
  Repository,
} from '@/features/repository/model/provider';
import { allProjects, projectScope } from '@/shared/api/keys';
import { orThrow } from '@/shared/api/query';
import { api } from '@/shared/api/rustrak';
import { repositoryQueries } from './queries';

type Selection = Omit<UpdateProjectRepository, 'installation_id'> & {
  repositoryId: number;
};

export function repositoryMutations(provider: Provider) {
  const queries = repositoryQueries(provider);
  return {
    disconnect: () =>
      mutationOptions({
        mutationFn: () => orThrow(api()[provider].disconnect()),
        meta: { invalidates: [queries.root(), allProjects()] },
      }),
    /** What every repository issue starts with, before a project's own. */
    setIssueTemplate: () =>
      mutationOptions({
        mutationFn: (template: IssueTemplate) =>
          orThrow(api()[provider].putIssueTemplate({ body: template })),
        meta: { invalidates: [queries.root()] },
      }),
    setRepository: (projectId: number) =>
      mutationOptions({
        mutationFn: ({
          repositoryId,
          repo_full_name,
          ...settings
        }: Selection): Promise<Repository | null> => {
          const path = { project_id: projectId };
          if (provider === 'gitea')
            return orThrow(
              api().gitea.putProjectRepository({
                path,
                body: {
                  ...settings,
                  auto_create_issues: settings.auto_create_issues ?? false,
                  code_mappings: settings.code_mappings ?? [],
                  repo_id: repositoryId,
                },
              }),
            );
          return provider === 'gitlab'
            ? orThrow(
                api().gitlab.putProjectRepository({
                  path,
                  body: {
                    ...settings,
                    auto_create_issues: settings.auto_create_issues ?? false,
                    code_mappings: settings.code_mappings ?? [],
                    gitlab_project_id: repositoryId,
                  },
                }),
              )
            : orThrow(
                api().github.putProjectRepository({
                  path,
                  body: {
                    ...settings,
                    repo_full_name,
                    installation_id: repositoryId,
                  },
                }),
              );
        },
        meta: { invalidates: [queries.all(projectId)] },
      }),
    removeRepository: (projectId: number) =>
      mutationOptions({
        mutationFn: () =>
          orThrow(
            api()[provider].deleteProjectRepository({
              path: { project_id: projectId },
            }),
          ),
        meta: { invalidates: [queries.all(projectId)] },
      }),
    syncCodeowners: (projectId: number) =>
      mutationOptions({
        mutationFn: () =>
          orThrow<Repository | null>(
            api()[provider].syncCodeowners({ path: { project_id: projectId } }),
          ),
        meta: { invalidates: [queries.all(projectId)] },
      }),
    createIssue: (projectId: number, issueId: string) =>
      mutationOptions({
        mutationFn: (input: CreateIssue) =>
          orThrow(
            api()[provider].createIssue({
              path: { project_id: projectId, issue_id: issueId },
              body: input,
            }),
          ),
        meta: { invalidates: [projectScope(projectId)] },
      }),
    linkIssue: (projectId: number, issueId: string) =>
      mutationOptions({
        mutationFn: (reference: string) =>
          orThrow(
            api()[provider].linkIssue({
              path: { project_id: projectId, issue_id: issueId },
              body: { reference },
            }),
          ),
        meta: { invalidates: [projectScope(projectId)] },
      }),
    unlinkIssue: (projectId: number, issueId: string) =>
      mutationOptions({
        mutationFn: (linkId: number) =>
          orThrow(
            api()[provider].unlinkIssue({
              path: {
                project_id: projectId,
                issue_id: issueId,
                link_id: linkId,
              },
            }),
          ),
        meta: { invalidates: [projectScope(projectId)] },
      }),
    setMyLogin: () =>
      mutationOptions({
        mutationFn: (login: string | null) =>
          orThrow(api()[provider].putMyLogin({ body: { login } })),
        meta: { invalidates: [queries.myLogin().queryKey] },
      }),
  };
}
export const githubMutations = {
  ...repositoryMutations('github'),
  /**
   * The form to post to GitHub so it creates an app already configured for
   * this server. Nothing is stored until GitHub calls back.
   */
  manifest: () =>
    mutationOptions({
      mutationFn: (organization: string | undefined) =>
        orThrow(api().github.manifest({ body: { organization } })),
    }),
};
export const gitlabMutations = {
  ...repositoryMutations('gitlab'),
  connect: () =>
    mutationOptions({
      mutationFn: (body: ConnectGitLab) =>
        orThrow(api().gitlab.connect({ body })),
      gcTime: 0,
      meta: { invalidates: [['gitlab'], allProjects()] },
    }),
  update: () =>
    mutationOptions({
      mutationFn: (body: UpdateGitLab) =>
        orThrow(api().gitlab.update({ body })),
      gcTime: 0,
      retry: false,
      meta: { invalidates: [['gitlab'], allProjects()] },
    }),
  test: () =>
    mutationOptions({
      mutationFn: () => orThrow(api().gitlab.testConnection()),
      meta: { invalidates: [['gitlab'], allProjects()] },
    }),
};
export const giteaMutations = {
  ...repositoryMutations('gitea'),
  /** Connects, or replaces the token of the instance already connected. */
  connect: () =>
    mutationOptions({
      mutationFn: (body: ConnectGitea) =>
        orThrow(api().gitea.connect({ body })),
      gcTime: 0,
      meta: { invalidates: [['gitea'], allProjects()] },
    }),
  newWebhookSecret: () =>
    mutationOptions({
      mutationFn: () => orThrow(api().gitea.newWebhookSecret()),
      gcTime: 0,
      meta: { invalidates: [['gitea']] },
    }),
  test: () =>
    mutationOptions({
      mutationFn: () => orThrow(api().gitea.testConnection()),
      meta: { invalidates: [['gitea'], allProjects()] },
    }),
};

import type {
  CreateGiteaIssue,
  CreateGitHubIssue,
  CreateGitLabIssue,
  GiteaIssueDraft,
  GiteaProjectRepository,
  GiteaRepository,
  GitHubIssueDraft,
  GitHubRepository,
  GitLabIssueDraft,
  GitLabProjectRepository,
  GitLabRepository,
  IssueGitea,
  IssueGitHub,
  IssueGitLab,
  ProjectRepository,
  Resource,
} from '@rustrak/client';

export type Provider = 'github' | 'gitlab' | 'gitea';
export type IssueDraft = GitHubIssueDraft | GitLabIssueDraft | GiteaIssueDraft;
export type RepositoryIssue = IssueGitHub | IssueGitLab | IssueGitea;
export type CreateIssue = CreateGitHubIssue &
  CreateGitLabIssue &
  CreateGiteaIssue;
export type Repository =
  ProjectRepository | GitLabProjectRepository | GiteaProjectRepository;
export type Choice = GitHubRepository | GitLabRepository | GiteaRepository;

export const providers = ['github', 'gitlab', 'gitea'] as const;
export const providerName = {
  github: 'GitHub',
  gitlab: 'GitLab',
  gitea: 'Gitea',
} as const satisfies Record<Provider, string>;
/** The permission for a project's repository. */
export const projectResource = {
  github: 'project-github',
  gitlab: 'project-gitlab',
  gitea: 'project-gitea',
} as const satisfies Record<Provider, Resource>;
/** The permission for the instance's connection. */
export const connectionResource = {
  github: 'github-app',
  gitlab: 'gitlab',
  gitea: 'gitea',
} as const satisfies Record<Provider, Resource>;
export const repositoryId = (repo: Repository | Choice) =>
  'gitlab_project_id' in repo
    ? repo.gitlab_project_id
    : 'repo_id' in repo
      ? repo.repo_id
      : repo.installation_id;

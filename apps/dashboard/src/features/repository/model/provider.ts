import type {
  CreateGitHubIssue,
  CreateGitLabIssue,
  GitHubIssueDraft,
  GitHubRepository,
  GitLabIssueDraft,
  GitLabProjectRepository,
  GitLabRepository,
  IssueGitHub,
  IssueGitLab,
  ProjectRepository,
} from '@rustrak/client';

export type Provider = 'github' | 'gitlab';
export type IssueDraft = GitHubIssueDraft | GitLabIssueDraft;
export type RepositoryIssue = IssueGitHub | IssueGitLab;
export type CreateIssue = CreateGitHubIssue & CreateGitLabIssue;
export type Repository = ProjectRepository | GitLabProjectRepository;
export type Choice = GitHubRepository | GitLabRepository;

export const providerName = { github: 'GitHub', gitlab: 'GitLab' } as const;
export const repositoryId = (repo: Repository | Choice) =>
  'gitlab_project_id' in repo ? repo.gitlab_project_id : repo.installation_id;

import type { IssueGitLab, IssueLink } from '@rustrak/client';
import { describe, expect, it } from 'vitest';
import { gitlabIssueActions } from './gitlab-issue-actions';

const link: IssueLink = {
  id: 1,
  issue_id: 'a',
  number: 12,
  title: 'Crash',
  url: 'https://gitlab.example.com/team/web/-/issues/12',
  repo_full_name: 'team/web',
  state: 'open',
  created_at: '2026-01-01T00:00:00Z',
};

function details(bound: boolean, links: IssueLink[] = []): IssueGitLab {
  return { repository_bound: bound, links, owners: [], suspect_commits: [] };
}

describe('GitLab issue actions', () => {
  it('lets an editor create or link from the issue alone, including the first link', () => {
    for (const links of [[], [link]]) {
      expect(gitlabIssueActions(details(true, links), true)).toEqual({
        links,
        canLink: true,
        readOnly: false,
      });
    }
  });

  it('keeps unlinking available after the repository is removed', () => {
    expect(gitlabIssueActions(details(false, [link]), true)).toEqual({
      links: [link],
      canLink: false,
      readOnly: false,
    });
    expect(gitlabIssueActions(details(false), true)).toBeNull();
  });

  it('shows readers only links, regardless of the current binding', () => {
    for (const bound of [true, false]) {
      expect(gitlabIssueActions(details(bound), false)).toBeNull();
      expect(gitlabIssueActions(details(bound, [link]), false)).toEqual({
        links: [link],
        canLink: false,
        readOnly: true,
      });
    }
  });

  it('offers no actions until the issue details load successfully', () => {
    expect(gitlabIssueActions(null, true)).toBeNull();
  });
});

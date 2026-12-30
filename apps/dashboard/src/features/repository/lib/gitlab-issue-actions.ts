import type { RepositoryIssue } from '@/features/repository/model/provider';

/** Issue editors can use the primary repository without reading its settings. */
export function gitlabIssueActions(
  code: RepositoryIssue | null,
  canUpdate: boolean,
) {
  if (!code) return null;
  const canLink =
    canUpdate && 'repository_bound' in code && code.repository_bound;
  if (!canLink && code.links.length === 0) return null;
  return { links: code.links, canLink, readOnly: !canUpdate };
}

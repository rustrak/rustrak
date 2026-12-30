import { GiteaMark } from './gitea-mark';
import { GitHubMark } from './github-mark';
import { GitLabMark } from './gitlab-mark';

const marks = { github: GitHubMark, gitlab: GitLabMark, gitea: GiteaMark };

/** The mark of whoever hosts the repository. */
export function RepositoryMark({
  provider,
  className,
}: {
  provider: keyof typeof marks;
  className?: string;
}) {
  const Mark = marks[provider];
  return <Mark className={className} />;
}

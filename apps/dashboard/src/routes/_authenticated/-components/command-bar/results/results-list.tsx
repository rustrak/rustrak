import type { IssueResponse } from '@rustrak/client';
import { IssuesIcon, Kbd } from '@rustrak/ui';
import { PlatformIcon } from 'platformicons';
import { type Ref, useMemo } from 'react';
import { useTranslations } from '@/shared/i18n/use-translations';
import { usePermissionsLater } from '@/shared/ui/hooks/use-permissions';
import { filterCommand } from '../command-score';
import {
  type CommandLink,
  type CommandProject,
  commandRow,
  generalCommands,
  issueRow,
  projectCommands,
  projectRow,
  settingsCommands,
} from '../commands';
import {
  CommandEmpty,
  CommandList,
  CommandGroup as Section,
} from '../primitives/command';
import { ProjectBadge, ScopeBadge } from './badges';
import { CommandRow, ROW_ICON } from './command-row';

/**
 * How many project-page rows a search will render.
 *
 * The flattened set is every project times every page, which on a full
 * instance is a thousand rows that cmdk would mount and then rescore on each
 * keystroke. So the matching runs here first, in plain JS over strings, and
 * only the best rows are ever mounted. Nothing is lost that anyone would have
 * read: a query returning more than this many project pages is a query that
 * needed narrowing, and the static links below are never subject to the cap.
 */
const SEARCH_ROW_LIMIT = 50;

export function ResultsList({
  ref,
  projects,
  query,
  issue,
  onNavigate,
  onHighlight,
}: {
  /**
   * The scroll container. Held by the palette so it can put the list back at
   * the top on each keystroke -- see `CommandBarDialog`.
   */
  ref: Ref<HTMLDivElement>;
  projects: CommandProject[];
  query: string;
  /** The issue the query names by its short id, when it names one. */
  issue: IssueResponse | null;
  onNavigate: (href: string) => void;
  /** Moves cmdk's selection to a hovered row, when the palette wants it moved. */
  onHighlight: (value: string) => void;
}) {
  const t = useTranslations();
  const permissions = usePermissionsLater();
  // Collapsed at rest, flattened while searching. A project is one row until
  // the viewer types, at which point every project's pages become candidates
  // and the list only gets long once a query is there to make it short again.
  const searching = query.trim().length > 0;

  /**
   * The project pages a query matches, best first and capped.
   *
   * Scored here rather than handed to cmdk row by row. It is the same function
   * cmdk would have called through `filter`, over the same string, so the rows
   * that survive are exactly the rows it would have kept and it still does the
   * final ordering -- the difference is that the thousand that do not survive
   * were never mounted. See `SEARCH_ROW_LIMIT`.
   */
  const matches = useMemo(() => {
    if (query.trim().length === 0) return [];

    const scored: {
      project: CommandProject;
      page: CommandLink;
      text: string;
      score: number;
    }[] = [];

    for (const project of projects) {
      for (const page of projectCommands(project, permissions)) {
        const text = `${project.name} ${t(page.labelKey)}`;
        const score = filterCommand(commandRow(page.href), query, [
          text,
          ...(page.keywords ?? []),
        ]);
        if (score > 0) scored.push({ project, page, text, score });
      }
    }

    // Stable, so projects that score alike stay in the order they arrived.
    return scored.sort((a, b) => b.score - a.score).slice(0, SEARCH_ROW_LIMIT);
  }, [projects, query, t, permissions]);

  // Only ever rendered by the search, where every project's pages sit in one
  // list, so the badge is unconditional: without it "Issues" appears once per
  // project with nothing to tell the rows apart.
  const pageRow = (
    project: CommandProject,
    page: CommandLink,
    text: string,
  ) => (
    <CommandRow
      key={page.href}
      value={commandRow(page.href)}
      text={text}
      keywords={page.keywords}
      label={t(page.labelKey)}
      description={t(page.descriptionKey)}
      badge={<ProjectBadge project={project} />}
      media={<page.icon className={ROW_ICON} />}
      onSelect={() => onNavigate(page.href)}
      onHover={() => onHighlight(commandRow(page.href))}
    />
  );

  const general = generalCommands(permissions);
  const settings = settingsCommands(permissions);

  const linkRows = (links: CommandLink[], badgeLabel?: string) =>
    links.map((link) => (
      <CommandRow
        key={link.href}
        value={commandRow(link.href)}
        text={t(link.labelKey)}
        keywords={link.keywords}
        label={t(link.labelKey)}
        description={t(link.descriptionKey)}
        badge={badgeLabel ? <ScopeBadge label={badgeLabel} /> : undefined}
        media={<link.icon className={ROW_ICON} />}
        onSelect={() => onNavigate(link.href)}
        onHover={() => onHighlight(commandRow(link.href))}
      />
    ));

  return (
    <CommandList ref={ref} className="min-w-0 flex-1 p-1.5">
      <CommandEmpty className="px-4 py-16">
        {t('commands.noResultsFor', { query: query.trim() })}
      </CommandEmpty>

      {searching ? (
        // One flat, relevance-ordered list. Grouping by project here spends a
        // heading on every match, which for a query that hits one page per
        // project is three headings for three rows.
        <Section heading={t('commands.resultsHeading')}>
          {issue ? (
            <CommandRow
              // cmdk reads keywords only when a row's value changes, so a new
              // query remounts it.
              key={`${issue.id}:${query}`}
              value={issueRow(issue.id)}
              text={issue.short_id}
              // What was typed named it (`API-007` for `API-7`), so it matches.
              keywords={[issue.title, query]}
              label={issue.short_id}
              description={issue.title}
              media={<IssuesIcon className={ROW_ICON} />}
              onSelect={() =>
                onNavigate(`/projects/${issue.project_id}/issues/${issue.id}`)
              }
              onHover={() => onHighlight(issueRow(issue.id))}
            />
          ) : null}
          {matches.map(({ project, page, text }) =>
            pageRow(project, page, text),
          )}
          {linkRows(general, t('commands.generalBadge'))}
          {linkRows(settings, t('commands.settingsBadge'))}
        </Section>
      ) : (
        <>
          <Section heading={t('commands.projectsHeading')}>
            {projects.map((project) => (
              <CommandRow
                key={project.id}
                value={projectRow(project.id)}
                text={project.name}
                keywords={['project', project.platform ?? '']}
                label={project.name}
                description={`${project.platform ?? t('commands.noPlatform')} · ${projectCommands(project, permissions).length} ${t('commands.pages')}`}
                media={
                  <PlatformIcon
                    platform={project.platform ?? 'other'}
                    size={16}
                    format="lg"
                    className="rounded-[3px]"
                  />
                }
                // Enter goes to the project, like every other row goes to its
                // page. Its pages are one Tab away instead of behind a mode
                // that replaced the whole list.
                onSelect={() => onNavigate(`/projects/${project.id}`)}
                onHover={() => onHighlight(projectRow(project.id))}
                // Advertises the shortcut on the row it applies to, which is
                // the only place anyone would look for it.
                trailing={
                  <Kbd className="opacity-0 group-data-[selected=true]/command-item:opacity-100 max-md:hidden">
                    ⇥
                  </Kbd>
                }
              />
            ))}
            {linkRows(general)}
          </Section>

          <Section heading={t('commands.settingsHeading')}>
            {linkRows(settings)}
          </Section>
        </>
      )}
    </CommandList>
  );
}

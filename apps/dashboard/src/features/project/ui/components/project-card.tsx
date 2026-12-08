import type { ProjectResponse } from '@rustrak/client';
import {
  ChevronRightIcon,
  cn,
  DeleteIcon,
  focusRing,
  interactiveTransition,
  Menu,
  MoreIcon,
  Sparkline,
  Text,
} from '@rustrak/ui';
import { PlatformIcon } from 'platformicons';
import type { ReactNode } from 'react';
import { useFormatter } from 'use-intl';
import {
  type ProjectHealth,
  projectHealth,
} from '@/features/project/lib/health';
import { useTranslations } from '@/shared/i18n/use-translations';
import { Link } from '@/shared/ui/components/link';
import { MetricDeltaText } from '@/shared/ui/components/metric-delta';

/**
 * Floor for the activity strip: it counts issues, and three concurrent issues
 * is already a busy hour for one project.
 */
const TREND_MIN_SCALE = 4;

/**
 * What `layout='list'` adds to each part once the list (`@container/list`) is
 * `@6xl` wide. The header dissolves into the row (`contents`) so its two
 * halves sit at either end, with the activity and the figures between; fixed
 * widths keep the columns aligned from one row to the next. The list's width,
 * not the viewport's, decides: the sidebar takes 256 px of the same screen,
 * and below 1152 px the two fixed columns leave the chart no room.
 */
const ROW = {
  article:
    '@6xl/list:flex-row @6xl/list:items-center @6xl/list:gap-6 @6xl/list:rounded-xl @6xl/list:py-3',
  header: '@6xl/list:contents',
  identity: '@6xl/list:w-80 @6xl/list:flex-none',
  trailing: '@6xl/list:order-last',
  activity: '@6xl/list:mt-0 @6xl/list:min-w-0 @6xl/list:flex-1',
  activityLabel: '@6xl/list:hidden',
  trend: '@6xl/list:h-8',
  figures:
    '@6xl/list:mt-0 @6xl/list:w-md @6xl/list:shrink-0 @6xl/list:border-t-0 @6xl/list:pt-0',
};
const CARD: Record<keyof typeof ROW, undefined> = {
  article: undefined,
  header: undefined,
  identity: undefined,
  trailing: undefined,
  activity: undefined,
  activityLabel: undefined,
  trend: undefined,
  figures: undefined,
};

interface ProjectCardProps {
  project: ProjectResponse;
  /** Absent when the reader may not delete it: no menu then. */
  onDelete?: (project: ProjectResponse) => void;
  /**
   * 'list' lays the same card out as one row in a wide list: who it is on
   * the left, the activity and the figures on the right. The parent must be
   * `@container/list`; narrower than `@6xl` it is the card again, since a
   * row has no room there.
   */
  layout?: 'cards' | 'list';
}

/**
 * One project on the projects page: who it is, whether it needs looking at,
 * and the four figures that decide which one you open first.
 *
 * Everything comes from the list response (`stats_period=24h`): a page of
 * cards is one request and two server queries, never one request per card.
 * The activity strip is the hand-drawn `Sparkline`, not a chart library, for
 * the same reason -- twenty cards must cost twenty SVGs and nothing else.
 *
 * The whole card is the link (the name's `::after` covers it), so the target
 * is the size of the card while the markup keeps one link with one name. The
 * actions menu sits above that layer.
 */
export function ProjectCard({
  project,
  onDelete,
  layout = 'cards',
}: ProjectCardProps) {
  const row = layout === 'list' ? ROW : CARD;
  const t = useTranslations('projects');
  const format = useFormatter();
  const { stats } = project;
  const health = stats ? projectHealth(stats) : 'quiet';
  // `digested`, not `stored`: retention empties the store of a project that
  // has long been sending events.
  const waiting = project.digested_event_count === 0;

  return (
    <article
      className={cn(
        'group/card @container relative flex flex-col rounded-2xl border border-border-subtle',
        'bg-surface px-5 pt-4.5 pb-4',
        row.article,
        'hover:border-border-strong',
        interactiveTransition,
        // The ring belongs to the card, not to the name inside it: keyboard
        // focus has to show the same target a pointer would hit.
        'has-[a:focus-visible]:ring-2 has-[a:focus-visible]:ring-ring',
      )}
    >
      <div className={cn('flex items-center gap-3', row.header)}>
        <div
          className={cn('flex min-w-0 flex-1 items-center gap-3', row.identity)}
        >
          <PlatformIcon
            platform={project.platform ?? 'other'}
            size={34}
            format="lg"
            className="shrink-0 rounded-lg"
          />
          <div className="flex min-w-24 flex-1 flex-col">
            <Link
              href={`/projects/${project.id}`}
              className={cn(
                'truncate text-section text-fg outline-none',
                'after:absolute after:inset-0 after:rounded-2xl',
              )}
            >
              {project.name}
            </Link>
            <Text variant="mono-sm" tone="meta" truncate>
              {project.slug}
            </Text>
          </div>

          <HealthBadge
            health={waiting ? 'waiting' : health}
            fatal={stats?.fatal_issues ?? 0}
          />
        </div>

        <div className={cn('flex items-center gap-3', row.trailing)}>
          {onDelete ? (
            <Menu
              align="end"
              trigger={
                <button
                  type="button"
                  aria-label={t('card.actions', { name: project.name })}
                  className={cn(
                    'relative z-10 flex size-control-xs items-center justify-center',
                    'rounded-md text-fg-meta hover:bg-surface-hover hover:text-fg',
                    'data-popup-open:bg-surface-hover',
                    interactiveTransition,
                    focusRing,
                  )}
                >
                  <MoreIcon size="lg" />
                </button>
              }
              actions={[
                {
                  id: 'delete',
                  label: t('actions.delete'),
                  icon: DeleteIcon,
                  tone: 'danger',
                  onSelect: () => onDelete(project),
                },
              ]}
            />
          ) : null}

          <ChevronRightIcon
            size="lg"
            aria-hidden="true"
            className={cn(
              'shrink-0 text-fg-ghost',
              'transition-[translate,color] duration-fast ease-standard',
              'group-hover/card:translate-x-0.5 group-hover/card:text-fg-subtle',
              'motion-reduce:transition-none',
            )}
          />
        </div>
      </div>

      <div className={cn('mt-5', row.activity)}>
        <div
          className={cn(
            'mb-2 flex items-baseline justify-between',
            row.activityLabel,
          )}
        >
          <Text variant="hint" tone="meta">
            {t('columns.issueActivity')}
          </Text>
          <Text variant="hint" tone="ghost">
            {t('card.lastDay')}
          </Text>
        </div>
        {stats ? (
          <Sparkline
            values={stats.trend}
            tone={health === 'critical' ? 'danger' : 'neutral'}
            label={t('trendLabel', { label: t('columns.issueActivity') })}
            minScale={TREND_MIN_SCALE}
            className={cn('h-10 w-full', row.trend)}
          />
        ) : (
          <div className={cn('h-10', row.trend)} />
        )}
      </div>

      {/* Four across only when the card is wide enough to keep every label
          whole: the grid, not the viewport, decides how wide a card is. */}
      <dl
        className={cn(
          'mt-4 grid grid-cols-2 gap-x-3 gap-y-3.5 border-t border-border-divider pt-3.5 @md:grid-cols-4',
          row.figures,
        )}
      >
        <Figure
          label={t('columns.events24h')}
          value={stats ? format.number(stats.events.current, 'compact') : '–'}
          delta={stats ? <MetricDeltaText metric={stats.events} /> : null}
        />
        <Figure
          label={t('card.newIssues')}
          value={stats ? format.number(stats.new_issues.current) : '–'}
          delta={stats ? <MetricDeltaText metric={stats.new_issues} /> : null}
        />
        <Figure
          label={t('card.openIssues')}
          value={stats ? format.number(stats.open_issues) : '–'}
        />
        <Figure
          label={t('card.stored')}
          value={format.number(project.stored_event_count, 'compact')}
        />
      </dl>
    </article>
  );
}

function Figure({
  label,
  value,
  delta,
}: {
  label: string;
  value: string;
  delta?: ReactNode;
}) {
  return (
    <div className="flex min-w-0 flex-col gap-0.5">
      <dt className="truncate text-hint text-fg-meta">{label}</dt>
      <dd className="flex flex-wrap items-baseline gap-x-1.5">
        <span className="text-value font-semibold text-fg tabular-nums">
          {value}
        </span>
        {delta}
      </dd>
    </div>
  );
}

/**
 * The one line that says this project needs you. Quiet projects get none: a
 * badge on every card is a badge on no card.
 */
function HealthBadge({
  health,
  fatal,
}: {
  health: ProjectHealth | 'waiting';
  fatal: number;
}) {
  const t = useTranslations('projects');

  if (health === 'quiet') return null;

  const tone = {
    critical: 'bg-sev-error-surface text-sev-error-fg',
    rising: 'bg-sev-warning-surface text-sev-warning-fg',
    waiting: 'bg-surface-hover text-fg-subtle',
  }[health];

  const label = {
    critical: t('fatalCount', { count: fatal }),
    rising: t('card.rising'),
    waiting: t('card.waiting'),
  }[health];

  return (
    <span
      className={cn(
        // Shrinks before the name does: on a phone the name is what matters.
        'flex h-6 min-w-0 items-center gap-1.5 rounded-md px-2 text-meta font-medium',
        tone,
      )}
    >
      <span
        aria-hidden="true"
        className="size-1.5 shrink-0 rounded-pill bg-current"
      />
      <span className="truncate">{label}</span>
    </span>
  );
}

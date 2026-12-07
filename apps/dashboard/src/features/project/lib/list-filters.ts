import type { ProjectActivity } from '@rustrak/client';
import { categoryPlatforms } from '@/shared/config/platforms';

/** The project types the list filters by: the picker's own categories. */
export const PROJECT_TYPES = [
  'browser',
  'server',
  'mobile',
  'desktop',
  'serverless',
  'gaming',
] as const;

export const PROJECT_STATUSES = ['active', 'inactive'] as const;

/** The windows activity is read over. */
export const ACTIVITY_PERIODS = ['24h', '7d', '30d', '90d'] as const;
export type ActivityPeriod = (typeof ACTIVITY_PERIODS)[number];

export interface ProjectListFilterSearch {
  /** Comma list of [`PROJECT_TYPES`]. */
  type?: string;
  status?: ProjectActivity;
  period?: ActivityPeriod;
}

/**
 * The list's filters as the API takes them. A window alone keeps the projects
 * active in it; a status alone is read over the last day. A type is every
 * platform under it, since a project stores its platform, not its type.
 */
export function projectListFilters({
  type,
  status,
  period,
}: ProjectListFilterSearch): {
  activity?: ProjectActivity;
  activity_period?: ActivityPeriod;
  platform?: string;
} {
  const platforms = new Set(
    (type?.split(',') ?? []).flatMap((t) =>
      categoryPlatforms(t).map((p) => p.id),
    ),
  );
  return {
    ...(status || period
      ? { activity: status ?? 'active', activity_period: period ?? '24h' }
      : {}),
    ...(platforms.size ? { platform: [...platforms].join(',') } : {}),
  };
}

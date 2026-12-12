import type { MenuAction } from '@rustrak/ui';
import type { Translate } from '@/shared/lib/error-copy';
import {
  type ArchiveChange,
  type SnoozeDetails,
  toggleArchive,
} from './status';

/** Sentry's durations, in minutes: half an hour to a week. */
const DURATIONS = [30, 120, 360, 1440, 10080];
const COUNTS = [1, 10, 100, 1000, 10000, 100000];
/** Sentry's windows, in minutes, after "from now". */
const WINDOWS = [
  { minutes: 60, key: 'perHour' },
  { minutes: 1440, key: 'perDay' },
  { minutes: 10080, key: 'perWeek' },
] as const;

const DAY = 1440;
const WEEK = 7 * DAY;

function duration(t: Translate, minutes: number): string {
  if (minutes % WEEK === 0)
    return t('archiveMenu.weeks', { count: minutes / WEEK });
  if (minutes % DAY === 0)
    return t('archiveMenu.days', { count: minutes / DAY });
  if (minutes % 60 === 0)
    return t('archiveMenu.hours', { count: minutes / 60 });
  return t('archiveMenu.minutes', { count: minutes });
}

/**
 * One count's folder: from now, or within each window.
 */
function countFolder(
  t: Translate,
  id: string,
  label: string,
  change: (window?: number) => ArchiveChange,
  apply: (change: ArchiveChange) => void,
): MenuAction {
  return {
    id,
    label,
    items: [
      {
        id: `${id}-now`,
        label: t('archiveMenu.fromNow'),
        onSelect: () => apply(change()),
      },
      ...WINDOWS.map(({ minutes, key }) => ({
        id: `${id}-${minutes}`,
        label: t(`archiveMenu.${key}`),
        onSelect: () => apply(change(minutes)),
      })),
    ],
  };
}

/**
 * Sentry's Archive menu: until escalating, forever, for a while, until it
 * occurs again so many times, or until it affects so many more users.
 */
export function archiveActions(
  t: Translate,
  apply: (change: ArchiveChange) => void,
): MenuAction[] {
  const snooze = (statusDetails: SnoozeDetails): ArchiveChange => ({
    status: 'ignored',
    statusDetails,
  });
  return [
    {
      id: 'until-escalating',
      label: t('archiveMenu.untilEscalating'),
      hint: t('archiveMenu.untilEscalatingHint'),
      shortcut: 'E',
      onSelect: () => apply(toggleArchive('unresolved')),
    },
    {
      id: 'forever',
      label: t('archiveMenu.forever'),
      onSelect: () =>
        apply({ status: 'ignored', substatus: 'archived_forever' }),
    },
    {
      id: 'for',
      label: t('archiveMenu.for'),
      items: DURATIONS.map((minutes) => ({
        id: `for-${minutes}`,
        label: duration(t, minutes),
        onSelect: () => apply(snooze({ ignoreDuration: minutes })),
      })),
    },
    {
      id: 'until-reoccur',
      label: t('archiveMenu.untilOccurs'),
      items: COUNTS.map((count) =>
        countFolder(
          t,
          `until-reoccur-${count}`,
          t('archiveMenu.times', { count }),
          (window) =>
            snooze(
              window
                ? { ignoreCount: count, ignoreWindow: window }
                : { ignoreCount: count },
            ),
          apply,
        ),
      ),
    },
    {
      id: 'until-affect',
      label: t('archiveMenu.untilAffects'),
      items: COUNTS.map((count) =>
        countFolder(
          t,
          `until-affect-${count}`,
          t('archiveMenu.users', { count }),
          (window) =>
            snooze(
              window
                ? { ignoreUserCount: count, ignoreUserWindow: window }
                : { ignoreUserCount: count },
            ),
          apply,
        ),
      ),
    },
  ];
}

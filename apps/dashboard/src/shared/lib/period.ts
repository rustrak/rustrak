/**
 * The time windows the project pages (overview, issues' releases, logs,
 * performance) are read through, so a window picked on one means the same on
 * the others. Agents and cron timelines keep their own lists on purpose.
 */
const OVERVIEW_PERIODS = ['24h', '7d', '14d', '30d'] as const;

export type OverviewPeriod = (typeof OVERVIEW_PERIODS)[number];

/** What `?period=` can hold. Absent is the default window, not all time. */
export const PERIOD_CHOICES = [...OVERVIEW_PERIODS, 'all'] as const;
export type PeriodChoice = (typeof PERIOD_CHOICES)[number];

/** The window a page opens on: two weeks, as Sentry's releases do. */
export const DEFAULT_PERIOD: OverviewPeriod = '14d';

/**
 * The windows of the performance pages. Their widest is 90 days, not all
 * time: the server reads `transactions` and `spans` over 90 days at most, as
 * Sentry does, so an "all time" there would name something it does not show.
 */
export const PERFORMANCE_PERIODS = [...OVERVIEW_PERIODS, '90d'] as const;
export type PerformancePeriod = (typeof PERFORMANCE_PERIODS)[number];

/**
 * `?period=` as a performance page reads it. `all`, from an address or a
 * saved view made when the pages offered it, is the widest window.
 */
export function performancePeriod(
  value: unknown,
): PerformancePeriod | undefined {
  if (value === 'all') return '90d';
  return PERFORMANCE_PERIODS.find((period) => period === value);
}

/**
 * The windows of the metrics page: the performance ones, and the last hour
 * and six, which the server reads in minutes, so a spike that just happened
 * can be seen.
 */
export const METRICS_PERIODS = ['1h', '6h', ...PERFORMANCE_PERIODS] as const;
export type MetricsPeriod = (typeof METRICS_PERIODS)[number];

/** `?period=` as the metrics page reads it. */
export function metricsPeriod(value: unknown): MetricsPeriod | undefined {
  return (
    METRICS_PERIODS.find((period) => period === value) ??
    performancePeriod(value)
  );
}

/** The `period` the API takes: all time is no period at all. */
export function apiPeriod(choice: PeriodChoice): OverviewPeriod | undefined {
  return choice === 'all' ? undefined : choice;
}

/** A window's length in hours: `24h` is 24, `7d` is 168. */
export function periodHours(period: `${number}${'h' | 'd'}`): number {
  const value = Number.parseInt(period, 10);
  return period.endsWith('d') ? value * 24 : value;
}

/**
 * Bucket width, in hours, for a window's charts.
 *
 * A 30-day window in hourly buckets is 720 bars in a tile a few hundred pixels
 * wide, which renders as noise. Widening the bucket with the window keeps the
 * bar count at 24 to 60 for every fixed period. All time (`undefined`) takes
 * the widest; the charts also cap how many bars they draw.
 */
export function overviewInterval(period?: OverviewPeriod): number {
  switch (period) {
    case '24h':
      return 1;
    case '7d':
      return 3;
    case '14d':
      return 6;
    case '30d':
      return 12;
    default:
      return 24;
  }
}

type PeriodStorage = Pick<Storage, 'getItem' | 'setItem'>;

const PERIOD_KEY = 'rustrak:period';

/**
 * The window last picked, so every other page opens on it rather than on the
 * default (#726). One for the whole instance, as Sentry keeps one per
 * organization (`global-selection:<org>` in localStorage). A page reads it
 * only when its address names no window: the address, and a default saved
 * view, still come first.
 *
 * An address keeps the window it was entered with (`enter`, on each new
 * address): a pick writes its window into the new address, so the address as
 * it was, still rendered while the new reads load, must keep reading the old
 * one; and a pick in another tab must not change one half of a page. A new
 * address without a window (another page, a saved view with none) takes the
 * last pick up.
 *
 * `storage` is read on every call, since touching it throws where the browser
 * refuses site data; the pages then open on the default, as before.
 */
export function createPeriodStore(storage: () => PeriodStorage) {
  const stored = () => {
    try {
      return storage().getItem(PERIOD_KEY);
    } catch {
      // Refused: see above.
      return null;
    }
  };
  let current: string | null | undefined;
  return {
    remember(period: string) {
      try {
        storage().setItem(PERIOD_KEY, period);
      } catch {
        // Refused: the pages keep opening on the default.
      }
    },
    /** The reader moves to an address with this search. */
    enter(search: Record<string, unknown>) {
      if (!('period' in search)) current = stored();
    },
    /** The window for a page, read through its own list (`read`). */
    read<P extends string>(read: (value: unknown) => P | undefined): P {
      if (current === undefined) current = stored();
      // The default is in every page's list.
      return read(current) ?? (DEFAULT_PERIOD as P);
    },
  };
}

/** The last picked window, in the browser's `localStorage`. */
export const lastPeriod = createPeriodStore(() => localStorage);

/** `?period=` as the project pages that offer all time read it. */
export function periodChoice(value: unknown): PeriodChoice | undefined {
  return PERIOD_CHOICES.find((period) => period === value);
}

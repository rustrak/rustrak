import type { IssueResponse } from '@rustrak/client';
import { resolveAgeDuration } from '@/shared/lib/resolve-age';

/**
 * Which release a resolved issue was resolved in, read from its
 * `status_details` as Sentry's group serializer writes them: `inNextRelease`
 * until the next release is known, then `inRelease`. A plain resolve has none.
 */
export type Resolution =
  | { kind: 'nextRelease' }
  | { kind: 'release'; version: string };

export function resolutionOf(
  issue: Pick<IssueResponse, 'status' | 'status_details'>,
): Resolution | null {
  if (issue.status !== 'resolved') return null;
  const details = issue.status_details;
  if (typeof details?.inRelease === 'string' && details.inRelease) {
    return { kind: 'release', version: details.inRelease };
  }
  if (details?.inNextRelease) return { kind: 'nextRelease' };
  return null;
}

/** A message key and its values, for the component to translate. */
export interface Message {
  key: string;
  values?: Record<string, string | number>;
}

const text = (value: unknown) =>
  typeof value === 'string' && value ? value : null;

/**
 * Sentry's three phrasings of a "resolved in release" activity: above the
 * release that was current (semver), in a known release, or in the upcoming
 * one while it is not known yet.
 */
export function resolvedInReleaseMessage(
  data: Record<string, unknown>,
): Message {
  const current = text(data.current_release_version);
  if (current) {
    return {
      key: 'activity.resolvedAfterRelease',
      values: { version: current },
    };
  }
  const version = text(data.version);
  if (version) {
    return { key: 'activity.resolvedInRelease', values: { version } };
  }
  return { key: 'activity.resolvedInNextRelease' };
}

/** A regression, and the release it came back in when the event had one. */
export function regressionMessage(data: Record<string, unknown>): Message {
  const version = text(data.version);
  return version
    ? { key: 'activity.regressionInRelease', values: { version } }
    : { key: 'activity.regression' };
}

/**
 * Auto resolve's activity (Sentry's `SET_RESOLVED_BY_AGE`): how long the
 * issue went without an event, or just inactivity when the age is missing.
 */
export function resolvedByAgeMessage(data: Record<string, unknown>): Message {
  const age = Number(data.age);
  if (!Number.isInteger(age) || age <= 0)
    return { key: 'activity.resolvedByAge' };
  const { unit, count } = resolveAgeDuration(age);
  return {
    key:
      unit === 'days'
        ? 'activity.resolvedByAgeDays'
        : 'activity.resolvedByAgeHours',
    values: { count },
  };
}

/** A window in minutes, in the largest unit that divides it. */
function window(minutes: number) {
  if (minutes % 1440 === 0) return { amount: minutes / 1440, unit: 'days' };
  if (minutes % 60 === 0) return { amount: minutes / 60, unit: 'hours' };
  return { amount: minutes, unit: 'minutes' };
}

/**
 * Sentry's `SET_ESCALATING` activity: the forecast it went over, or the
 * condition of the archive that ran out (`expired_snooze`).
 */
export function escalatingMessage(data: Record<string, unknown>): Message {
  const forecast = Number(data.forecast);
  if (forecast > 0) return { key: 'activity.escalating', values: { forecast } };
  const snooze = (data.expired_snooze ?? {}) as Record<string, unknown>;
  const count = Number(snooze.count);
  const users = Number(snooze.user_count);
  const [n, win, name] =
    count > 0
      ? [count, Number(snooze.window), 'Events']
      : [users, Number(snooze.user_window), 'Users'];
  if (!(n > 0)) return { key: 'activity.escalatingFlagged' };
  return win > 0
    ? {
        key: `activity.escalatingAfter${name}Within`,
        values: { count: n, ...window(win) },
      }
    : { key: `activity.escalatingAfter${name}`, values: { count: n } };
}

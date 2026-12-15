import type { AlertType } from '@rustrak/client';

/**
 * The triggers a rule can fire on, in the order they are offered.
 */
export const alertTypes = [
  'new_issue',
  'regression',
  'new_feedback',
  'new_event',
  'escalating',
  'resolved',
] as const satisfies AlertType[];

/** What a new alert starts on: an issue's life, as Sentry's new alerts do. */
export const defaultAlertTypes: AlertType[] = [
  'new_issue',
  'regression',
  'escalating',
  'resolved',
];

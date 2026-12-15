import type { AlertType } from '@rustrak/client';

/**
 * The triggers a rule can fire on, in the order they are offered.
 */
export const alertTypes: { type: AlertType }[] = [
  { type: 'new_issue' },
  { type: 'regression' },
  { type: 'new_feedback' },
  { type: 'new_event' },
  { type: 'escalating' },
  { type: 'resolved' },
];

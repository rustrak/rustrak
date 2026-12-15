import { z } from 'zod';
import { alertTypes } from '@/features/alert/model/alert-types';
import type { Translate } from '@/shared/lib/error-copy';
import { issueTypes, levels } from '@/shared/lib/rule-conditions';

/**
 * What the alert rule dialog collects.
 *
 * `routing_map` is optional and, in practice, never written by the form: per
 * channel routing is held outside the schema by `useChannelRouting`, because
 * which fields a channel needs depends on the provider it points at and
 * cannot be expressed as a fixed shape here.
 */

export function alertRuleFormSchema(t: Translate) {
  return z.object({
    name: z.string().min(1, t('validation.nameRequired')).max(255),
    // The form never lets go of the last one.
    alert_types: z.array(z.enum(alertTypes)).min(1),
    selected_integration_ids: z.array(z.number()),
    routing_map: z
      .record(z.string(), z.record(z.string(), z.string()))
      .optional(),
    is_enabled: z.boolean(),
    // An emptied number input reads as NaN; the message says what fits.
    cooldown_minutes: z
      .number({ error: t('validation.cooldownMinutes') })
      .int(t('validation.cooldownMinutes'))
      .min(0, t('validation.cooldownMinutes')),
    min_level: z.enum([...levels, 'any']),
    /** Picked names, each whole: one may contain a comma. */
    environments: z.array(z.string()),
    min_events: z
      .number({ error: t('validation.minEvents') })
      .int(t('validation.minEvents'))
      .min(1, t('validation.minEvents')),
    issue_type: z.enum([...issueTypes, 'any']),
    issue_type_include: z.boolean(),
  });
}

export type AlertRuleFormData = z.infer<ReturnType<typeof alertRuleFormSchema>>;

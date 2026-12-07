import type {
  MetricAggregate,
  MetricMonitor,
  MetricMonitorInput,
  ThresholdComparison,
} from '@rustrak/client';
import { z } from 'zod';
import type { Translate } from '@/shared/lib/error-copy';
import {
  AGGREGATES,
  aggregateFor,
  fromQuery,
  metricFromId,
  metricId,
  unitParam,
} from './metric-view';

/** The windows a monitor reads over, in minutes: the server's, Sentry's. */
export const WINDOWS = [
  5, 10, 15, 30, 60, 120, 180, 240, 360, 720, 1440,
] as const;

export const COMPARISONS: readonly ThresholdComparison[] = ['above', 'below'];

/** What the monitor form collects: the metric query, then the rule. */
export function metricMonitorSchema(t: Translate) {
  return z
    .object({
      name: z
        .string()
        .trim()
        .min(1, t('monitors.validation.nameRequired'))
        .max(200, t('monitors.validation.nameTooLong', { max: 200 })),
      /** `type:name`, see `metricId`. */
      metric: z
        .string()
        .refine(
          (id) => metricFromId(id) !== undefined,
          t('monitors.validation.metric'),
        ),
      aggregate: z.string(),
      /** `key:value` pairs, as the metrics page writes them. */
      query: z.string().refine(
        // What the server would refuse reads as no filter at all.
        (q) => q.trim() === '' || fromQuery(q).length > 0,
        t('monitors.validation.query'),
      ),
      /** Empty is every environment. */
      environment: z.string(),
      comparison: z.enum(['above', 'below']),
      // A cleared number input is NaN.
      threshold: z
        .number({ error: t('monitors.validation.threshold') })
        .finite({ error: t('monitors.validation.threshold') }),
      window_minutes: z
        .number()
        .refine(
          (minutes) => (WINDOWS as readonly number[]).includes(minutes),
          t('monitors.validation.window'),
        ),
    })
    .refine(
      ({ metric, aggregate }) => {
        const ref = metricFromId(metric);
        return (
          !ref ||
          (AGGREGATES[ref.metric_type] as readonly string[]).includes(aggregate)
        );
      },
      { path: ['aggregate'], message: t('monitors.validation.aggregate') },
    );
}

export type MetricMonitorForm = z.infer<ReturnType<typeof metricMonitorSchema>>;

/** Where a new monitor opens: the metrics page's query, when it came from one. */
export interface MonitorPrefill {
  metric?: string;
  agg?: MetricAggregate;
  q?: string;
  environment?: string;
}

/** A new monitor on `prefill`'s query, over the last 5 minutes, above a threshold to fill in. */
export function newMonitorForm(prefill: MonitorPrefill): MetricMonitorForm {
  const ref = prefill.metric ? metricFromId(prefill.metric) : undefined;
  return {
    name: '',
    metric: ref ? metricId(ref) : '',
    aggregate: ref ? aggregateFor(ref.metric_type, prefill.agg) : '',
    query: prefill.q ?? '',
    environment: prefill.environment ?? '',
    comparison: 'above',
    threshold: Number.NaN,
    window_minutes: 5,
  };
}

export function formFromMonitor(
  monitor: Pick<
    MetricMonitor,
    | 'name'
    | 'metric_name'
    | 'metric_type'
    | 'metric_unit'
    | 'aggregate'
    | 'query'
    | 'environment'
    | 'comparison'
    | 'threshold'
    | 'window_minutes'
  >,
): MetricMonitorForm {
  return {
    name: monitor.name,
    metric: metricId({
      name: monitor.metric_name,
      metric_type: monitor.metric_type,
      // The API's `none` is no unit; null, any.
      ...(monitor.metric_unit !== null && {
        unit: monitor.metric_unit === 'none' ? null : monitor.metric_unit,
      }),
    }),
    aggregate: monitor.aggregate,
    query: monitor.query ?? '',
    environment: monitor.environment ?? '',
    comparison: monitor.comparison,
    threshold: monitor.threshold,
    window_minutes: monitor.window_minutes,
  };
}

/** The form as the API takes a monitor. Only for a form the schema passed. */
export function inputFromForm(form: MetricMonitorForm): MetricMonitorInput {
  const ref = metricFromId(form.metric);
  if (!ref) throw new Error('a monitor form without a metric');
  return {
    name: form.name.trim(),
    metric_name: ref.name,
    metric_type: ref.metric_type,
    metric_unit: unitParam(ref) ?? null,
    aggregate: form.aggregate as MetricAggregate,
    query: form.query.trim() || null,
    environment: form.environment || null,
    window_minutes: form.window_minutes,
    comparison: form.comparison,
    threshold: form.threshold,
  };
}

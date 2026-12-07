import type { MonitorPrefill } from '@/features/metric/model/metric-monitor';
import { type MetricRef, metricId } from '@/features/metric/model/metric-view';

/**
 * A metric's page, by the metric or its id, keeping the scope (`period`,
 * `environment`...) it was opened in. An empty value is left out.
 */
export function metricHref(
  projectId: number,
  metric: MetricRef | string,
  scope: Record<string, unknown> = {},
) {
  const search = new URLSearchParams({
    metric: typeof metric === 'string' ? metric : metricId(metric),
  });
  for (const [key, value] of Object.entries(scope)) {
    if (value !== undefined && value !== null && value !== '') {
      search.set(key, String(value));
    }
  }
  return `/projects/${projectId}/metrics/summary?${search}`;
}

/** The alerts' form for a new metric monitor, on a query when it has one. */
export function newMonitorHref(
  projectId: number,
  prefill: MonitorPrefill = {},
) {
  const search = new URLSearchParams({ type: 'metric_monitor' });
  if (prefill.metric) search.set('metric', prefill.metric);
  if (prefill.agg) search.set('agg', prefill.agg);
  if (prefill.q) search.set('q', prefill.q);
  if (prefill.environment) search.set('environment', prefill.environment);
  return `/projects/${projectId}/alerts/new?${search}`;
}

/** A metric monitor's form. */
export function monitorEditHref(projectId: number, monitorId: string) {
  return `/projects/${projectId}/alerts/monitors/${monitorId}/edit`;
}

/** The alerts' tab of metric monitors. */
export function monitorsHref(projectId: number) {
  return `/projects/${projectId}/alerts?view=monitors`;
}

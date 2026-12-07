/**
 * Reads for the metric feature: the metrics a project sends, one metric over
 * time and folded over the window, its samples, the attributes it can be
 * split by, and what else a sample's trace holds.
 */
import type {
  MetricsAggregatesData,
  MetricsAttributesData,
  MetricsListData,
  MetricsOverviewData,
  MetricsSamplesData,
  MetricsTimeseriesData,
} from '@rustrak/client';
import { queryOptions } from '@tanstack/react-query';
import { projectScope } from '@/shared/api/keys';
import { orThrow } from '@/shared/api/query';
import { api } from '@/shared/api/rustrak';

type ListQuery = NonNullable<MetricsListData['query']>;
type TimeseriesQuery = MetricsTimeseriesData['query'];
type AggregatesQuery = MetricsAggregatesData['query'];
type OverviewQuery = NonNullable<MetricsOverviewData['query']>;
type SamplesQuery = MetricsSamplesData['query'];
type AttributesQuery = MetricsAttributesData['query'];

export const metricQueries = {
  all: (projectId: number) => [...projectScope(projectId), 'metrics'] as const,
  list: (projectId: number, query: ListQuery = {}) =>
    queryOptions({
      queryKey: [...metricQueries.all(projectId), 'list', query],
      queryFn: ({ signal }) =>
        orThrow(
          api().metrics.list({
            path: { project_id: projectId },
            query,
            signal,
          }),
        ),
    }),
  timeseries: (projectId: number, query: TimeseriesQuery) =>
    queryOptions({
      queryKey: [...metricQueries.all(projectId), 'timeseries', query],
      queryFn: ({ signal }) =>
        orThrow(
          api().metrics.timeseries({
            path: { project_id: projectId },
            query,
            signal,
          }),
        ),
    }),
  /** The window at a glance: figures, samples by type, each metric's trend. */
  overview: (projectId: number, query: OverviewQuery) =>
    queryOptions({
      queryKey: [...metricQueries.all(projectId), 'overview', query],
      queryFn: ({ signal }) =>
        orThrow(
          api().metrics.overview({
            path: { project_id: projectId },
            query,
            signal,
          }),
        ),
    }),
  aggregates: (projectId: number, query: AggregatesQuery) =>
    queryOptions({
      queryKey: [...metricQueries.all(projectId), 'aggregates', query],
      queryFn: ({ signal }) =>
        orThrow(
          api().metrics.aggregates({
            path: { project_id: projectId },
            query,
            signal,
          }),
        ),
    }),
  /** A trace's errors, logs, spans and metrics, counted. */
  traceSummary: (projectId: number, traceId: string) =>
    queryOptions({
      queryKey: [...metricQueries.all(projectId), 'trace', traceId],
      queryFn: ({ signal }) =>
        orThrow(
          api().traces.summary({
            path: { project_id: projectId, trace_id: traceId },
            signal,
          }),
        ),
    }),
  samples: (projectId: number, query: SamplesQuery) =>
    queryOptions({
      queryKey: [...metricQueries.all(projectId), 'samples', query],
      queryFn: ({ signal }) =>
        orThrow(
          api().metrics.samples({
            path: { project_id: projectId },
            query,
            signal,
          }),
        ),
    }),
  attributes: (projectId: number, query: AttributesQuery) =>
    queryOptions({
      queryKey: [...metricQueries.all(projectId), 'attributes', query],
      queryFn: ({ signal }) =>
        orThrow(
          api().metrics.attributes({
            path: { project_id: projectId },
            query,
            signal,
          }),
        ),
    }),
  monitors: (projectId: number) =>
    queryOptions({
      queryKey: [...metricQueries.all(projectId), 'monitors'],
      queryFn: ({ signal }) =>
        orThrow(
          api().metricMonitors.list({
            path: { project_id: projectId },
            signal,
          }),
        ),
    }),
  monitor: (projectId: number, monitorId: string) =>
    queryOptions({
      queryKey: [...metricQueries.all(projectId), 'monitors', monitorId],
      queryFn: ({ signal }) =>
        orThrow(
          api().metricMonitors.get({
            path: { project_id: projectId, monitor_id: monitorId },
            signal,
          }),
        ),
    }),
};

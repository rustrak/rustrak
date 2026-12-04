import type { MetricMonitorInput } from '@rustrak/client';
import { mutationOptions } from '@tanstack/react-query';
import { orThrow } from '@/shared/api/query';
import { api } from '@/shared/api/rustrak';
import { metricQueries } from './queries';

/** Every write changes the list of monitors, and nothing else of the slice. */
export const metricMutations = {
  createMonitor: (projectId: number) =>
    mutationOptions({
      mutationFn: (body: MetricMonitorInput) =>
        orThrow(
          api().metricMonitors.create({
            path: { project_id: projectId },
            body,
          }),
        ),
      meta: { invalidates: [metricQueries.monitors(projectId).queryKey] },
    }),
  updateMonitor: (projectId: number, monitorId: string) =>
    mutationOptions({
      mutationFn: (body: MetricMonitorInput) =>
        orThrow(
          api().metricMonitors.update({
            path: { project_id: projectId, monitor_id: monitorId },
            body,
          }),
        ),
      meta: { invalidates: [metricQueries.monitors(projectId).queryKey] },
    }),
  deleteMonitor: (projectId: number, monitorId: string) =>
    mutationOptions({
      mutationFn: () =>
        orThrow(
          api().metricMonitors.delete({
            path: { project_id: projectId, monitor_id: monitorId },
          }),
        ),
      // Dropped before the monitors refetch: asking again for a deleted
      // monitor can only answer 404.
      onSuccess: (_data, _variables, _result, { client }) =>
        client.removeQueries({
          queryKey: metricQueries.monitor(projectId, monitorId).queryKey,
        }),
      meta: { invalidates: [metricQueries.monitors(projectId).queryKey] },
    }),
};

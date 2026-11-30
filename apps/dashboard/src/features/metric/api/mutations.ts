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
      meta: { invalidates: [metricQueries.monitors(projectId).queryKey] },
    }),
};

import type { CreateUptimeMonitor, UpdateUptimeMonitor } from '@rustrak/client';
import { mutationOptions } from '@tanstack/react-query';
import { orThrow } from '@/shared/api/query';
import { api } from '@/shared/api/rustrak';
import { uptimeQueries } from './queries';

/** Every write changes the list, and an edit or a delete the monitor itself. */
export const uptimeMutations = {
  create: (projectId: number) =>
    mutationOptions({
      mutationFn: (body: CreateUptimeMonitor) =>
        orThrow(api().uptime.create({ path: { project_id: projectId }, body })),
      meta: { invalidates: [uptimeQueries.all(projectId)] },
    }),
  update: (projectId: number) =>
    mutationOptions({
      mutationFn: ({ id, body }: { id: string; body: UpdateUptimeMonitor }) =>
        orThrow(
          api().uptime.update({
            path: { project_id: projectId, monitor_id: id },
            body,
          }),
        ),
      meta: { invalidates: [uptimeQueries.all(projectId)] },
    }),
  delete: (projectId: number, id: string) =>
    mutationOptions({
      mutationFn: () =>
        orThrow(
          api().uptime.delete({
            path: { project_id: projectId, monitor_id: id },
          }),
        ),
      // Dropped before the list refetches: asking again for a deleted
      // monitor can only answer 404.
      onSuccess: (_data, _variables, _result, { client }) =>
        client.removeQueries({
          queryKey: uptimeQueries.monitor(projectId, id),
        }),
      meta: { invalidates: [uptimeQueries.all(projectId)] },
    }),
};

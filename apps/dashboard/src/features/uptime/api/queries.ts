import type { UptimeListChecksData } from '@rustrak/client';
import { queryOptions } from '@tanstack/react-query';
import { projectScope } from '@/shared/api/keys';
import { orThrow } from '@/shared/api/query';
import { api } from '@/shared/api/rustrak';

export const uptimeQueries = {
  all: (projectId: number) => [...projectScope(projectId), 'uptime'] as const,
  list: (projectId: number) =>
    queryOptions({
      queryKey: [...uptimeQueries.all(projectId), 'list'],
      queryFn: ({ signal }) =>
        orThrow(api().uptime.list({ path: { project_id: projectId }, signal })),
    }),
  /** One monitor: its detail and its checks. */
  monitor: (projectId: number, id: string) =>
    [...uptimeQueries.all(projectId), 'monitor', id] as const,
  detail: (projectId: number, id: string) =>
    queryOptions({
      queryKey: [...uptimeQueries.monitor(projectId, id), 'detail'],
      queryFn: ({ signal }) =>
        orThrow(
          api().uptime.get({
            path: { project_id: projectId, monitor_id: id },
            signal,
          }),
        ),
    }),
  checks: (
    projectId: number,
    id: string,
    query: UptimeListChecksData['query'] = {},
  ) =>
    queryOptions({
      queryKey: [...uptimeQueries.monitor(projectId, id), 'checks', query],
      queryFn: ({ signal }) =>
        orThrow(
          api().uptime.listChecks({
            path: { project_id: projectId, monitor_id: id },
            query,
            signal,
          }),
        ),
    }),
};

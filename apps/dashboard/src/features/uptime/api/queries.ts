import type { UptimeListChecksData } from '@rustrak/client';
import { queryOptions } from '@tanstack/react-query';
import { projectScope } from '@/shared/api/keys';
import { orThrow } from '@/shared/api/query';
import { api } from '@/shared/api/rustrak';

/**
 * The runner checks at most once a minute; asking every 30 s shows a check
 * within half a minute of it running, while the page stays open.
 */
const REFRESH_MS = 30_000;

export const uptimeQueries = {
  all: (projectId: number) => [...projectScope(projectId), 'uptime'] as const,
  list: (projectId: number) =>
    queryOptions({
      queryKey: [...uptimeQueries.all(projectId), 'list'],
      queryFn: ({ signal }) =>
        orThrow(api().uptime.list({ path: { project_id: projectId }, signal })),
      refetchInterval: REFRESH_MS,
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
      refetchInterval: REFRESH_MS,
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
      // Only the newest page gains rows; an older one stays as it is.
      refetchInterval: (query.page ?? 1) === 1 ? REFRESH_MS : false,
    }),
};

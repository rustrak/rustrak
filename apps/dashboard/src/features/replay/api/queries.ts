import type { ReplaysListData } from '@rustrak/client';
import { queryOptions } from '@tanstack/react-query';
import { projectScope } from '@/shared/api/keys';
import { orThrow } from '@/shared/api/query';
import { api } from '@/shared/api/rustrak';

type ReplaysListQuery = NonNullable<ReplaysListData['query']>;

/** The latest replays that recorded one of an issue's errors. */
export function issueReplays(projectId: number, issueId: string) {
  return replayQueries.list(projectId, { issue_id: issueId, per_page: 5 });
}

export const replayQueries = {
  all: (projectId: number) => [...projectScope(projectId), 'replays'] as const,
  /** A page of a project's replays, the latest started first. */
  list: (projectId: number, query: ReplaysListQuery) =>
    queryOptions({
      queryKey: [...replayQueries.all(projectId), 'list', query],
      queryFn: ({ signal }) =>
        orThrow(
          api().replays.list({
            path: { project_id: projectId },
            query,
            signal,
          }),
        ),
    }),
  detail: (projectId: number, replayId: string) =>
    queryOptions({
      queryKey: [...replayQueries.all(projectId), 'detail', replayId],
      queryFn: ({ signal }) =>
        orThrow(
          api().replays.get({
            path: { project_id: projectId, replay_id: replayId },
            signal,
          }),
        ),
    }),
  /** The elements clicks went unanswered on, the most dead clicks first. */
  selectors: (projectId: number, query: { page: number; per_page: number }) =>
    queryOptions({
      queryKey: [...replayQueries.all(projectId), 'selectors', query],
      queryFn: ({ signal }) =>
        orThrow(
          api().replays.selectors({
            path: { project_id: projectId },
            query,
            signal,
          }),
        ),
    }),
  /** The browsers, systems and environments the filters can offer. */
  facets: (projectId: number) =>
    queryOptions({
      queryKey: [...replayQueries.all(projectId), 'facets'],
      queryFn: ({ signal }) =>
        orThrow(
          api().replays.facets({ path: { project_id: projectId }, signal }),
        ),
    }),
  /** The errors sent while it was recording, for its timeline. */
  errors: (projectId: number, replayId: string) =>
    queryOptions({
      queryKey: [...replayQueries.all(projectId), 'errors', replayId],
      queryFn: ({ signal }) =>
        orThrow(
          api().replays.errors({
            path: { project_id: projectId, replay_id: replayId },
            signal,
          }),
        ),
    }),
  /** Every value each of its tags took, by key. */
  tags: (projectId: number, replayId: string) =>
    queryOptions({
      queryKey: [...replayQueries.all(projectId), 'tags', replayId],
      queryFn: ({ signal }) =>
        orThrow(
          api().replays.tags({
            path: { project_id: projectId, replay_id: replayId },
            signal,
          }),
        ),
    }),
  /** The transactions of the traces it recorded, oldest first. */
  traces: (projectId: number, replayId: string) =>
    queryOptions({
      queryKey: [...replayQueries.all(projectId), 'traces', replayId],
      queryFn: ({ signal }) =>
        orThrow(
          api().replays.traces({
            path: { project_id: projectId, replay_id: replayId },
            signal,
          }),
        ),
    }),
  /**
   * What the player plays. A replay still recording grows: a later visit asks
   * again, but coming back to the tab does not download it whole.
   */
  recording: (projectId: number, replayId: string) =>
    queryOptions({
      queryKey: [...replayQueries.all(projectId), 'recording', replayId],
      queryFn: ({ signal }) =>
        orThrow(
          api().replays.recording({
            path: { project_id: projectId, replay_id: replayId },
            signal,
          }),
        ),
      refetchOnWindowFocus: false,
      refetchOnReconnect: false,
    }),
};

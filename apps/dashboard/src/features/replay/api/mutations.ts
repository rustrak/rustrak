import { mutationOptions } from '@tanstack/react-query';
import { orThrow } from '@/shared/api/query';
import { api } from '@/shared/api/rustrak';
import { replayQueries } from './queries';

export const replayMutations = {
  delete: (projectId: number, replayId: string) =>
    mutationOptions({
      mutationFn: () =>
        orThrow(
          api().replays.delete({
            path: { project_id: projectId, replay_id: replayId },
          }),
        ),
      // Its own reads are left alone: the page still showing it would ask
      // again and get a 404. What lists it is read afresh.
      meta: {
        invalidates: ['list', 'selectors', 'facets'].map((read) => [
          ...replayQueries.all(projectId),
          read,
        ]),
      },
    }),
};

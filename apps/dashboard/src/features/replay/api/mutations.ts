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
      // Nothing of it stays in the browser either. An address may write its id
      // without dashes, and its reads are kept under the id they were asked by.
      onSuccess: (_data, _variables, _result, { client }) =>
        client.removeQueries({
          queryKey: replayQueries.all(projectId),
          predicate: ({ queryKey }) =>
            String(queryKey.at(-1)).replaceAll('-', '') ===
            replayId.replaceAll('-', ''),
        }),
      meta: {
        invalidates: ['list', 'selectors', 'facets'].map((read) => [
          ...replayQueries.all(projectId),
          read,
        ]),
      },
    }),
};

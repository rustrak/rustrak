/**
 * The replay an event was sent from: `contexts.replay.replay_id`, which the
 * server sets from the envelope, or the `replayId` tag the browser SDK adds.
 * Tags come as pairs or as an object, as SDKs send either.
 */
export function replayIdOf(event: Record<string, unknown>): string | undefined {
  const contexts = event.contexts as
    | { replay?: { replay_id?: unknown } }
    | undefined;
  const fromContext = contexts?.replay?.replay_id;
  if (typeof fromContext === 'string' && fromContext) return fromContext;
  const tags = event.tags;
  const tag = Array.isArray(tags)
    ? (
        tags.find((t) => Array.isArray(t) && t[0] === 'replayId') as
          | [string, unknown]
          | undefined
      )?.[1]
    : (tags as Record<string, unknown> | undefined)?.replayId;
  return typeof tag === 'string' && tag ? tag : undefined;
}

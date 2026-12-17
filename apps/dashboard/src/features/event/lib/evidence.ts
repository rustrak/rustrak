/** What the server found, in reading order: the keys of `occurrence.evidence`. */
const EVIDENCE = ['component_name', 'clicked_element', 'selector'] as const;

type Evidence = (typeof EVIDENCE)[number];

/**
 * What a rage click was on, from an event the server raised itself. Empty for
 * any other event.
 */
export function readEvidence(
  eventData: Record<string, unknown>,
): [Evidence, string][] {
  const occurrence = eventData.occurrence as
    | { evidence?: Record<string, unknown> }
    | undefined;
  return EVIDENCE.flatMap((key) => {
    const value = occurrence?.evidence?.[key];
    return typeof value === 'string' && value ? [[key, value]] : [];
  });
}

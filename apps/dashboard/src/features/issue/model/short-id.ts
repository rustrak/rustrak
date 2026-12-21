/**
 * `text` as an issue's short id, in the form the server writes it
 * (`Issue::short_id`): the project's slug upper-cased, `-`, and the issue's
 * number in decimal (`MY-API-123`). `null` for any other search.
 */
export function asShortId(text: string): string | null {
  const id = text.trim().toUpperCase();
  return /^[A-Z0-9][A-Z0-9-]*-\d+$/.test(id) ? id : null;
}

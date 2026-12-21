/**
 * `text` as an issue's short id, in the form the server writes it
 * (`Issue::short_id`): the project's slug upper-cased, `-`, and the issue's
 * number in decimal (`MY-API-123`). `null` for any other search.
 */
export function asShortId(text: string): string | null {
  const id = text.trim().toUpperCase();
  if (!/^[A-Z0-9][A-Z0-9-]*-\d+$/.test(id)) return null;
  // `API-007` names `API-7`: the server reads the number as a number.
  return id.replace(/-0*(\d+)$/, '-$1');
}

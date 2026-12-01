/** The part of a token that says which token created it. */
interface Linked {
  id: number;
  parent_token_id: number | null;
}

/**
 * How many tokens revoking `id` revokes with it: the server cascades to every
 * token it created, and to theirs.
 */
export function revokedWith(tokens: Linked[], id: number): number {
  const children = tokens.filter((t) => t.parent_token_id === id);
  return children.reduce((n, c) => n + 1 + revokedWith(tokens, c.id), 0);
}

/** The token that created `token`, when it is in the list. */
export function createdBy<T extends Linked>(
  tokens: T[],
  token: Linked,
): T | undefined {
  return tokens.find((t) => t.id === token.parent_token_id);
}

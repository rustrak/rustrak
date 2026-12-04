import { describe, expect, it } from 'vitest';
import { createdBy, revokedWith } from './lineage';

const token = (id: number, parent_token_id: number | null) => ({
  id,
  parent_token_id,
});

describe('revokedWith', () => {
  it('counts every token a token created, and theirs, down the line', () => {
    const tokens = [
      token(1, null),
      token(2, 1),
      token(3, 2),
      token(4, 1),
      token(5, null),
    ];
    expect(revokedWith(tokens, 1)).toBe(3);
    expect(revokedWith(tokens, 2)).toBe(1);
    expect(revokedWith(tokens, 5)).toBe(0);
  });
});

describe('createdBy', () => {
  it('finds the token that created one, if it is listed', () => {
    const tokens = [token(1, null), token(2, 1), token(3, 9)];
    expect(createdBy(tokens, tokens[1])).toBe(tokens[0]);
    expect(createdBy(tokens, tokens[0])).toBeUndefined();
    expect(createdBy(tokens, tokens[2])).toBeUndefined();
  });
});

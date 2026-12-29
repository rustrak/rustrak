import { describe, expect, it } from 'vitest';
import { basePathFor } from './base-path';

describe('basePathFor', () => {
  it('is the configured path without its trailing slash', () => {
    expect(basePathFor('/rustrak/', '/rustrak/projects')).toBe('/rustrak');
    expect(basePathFor('/rustrak/', '/rustrak')).toBe('/rustrak');
    expect(basePathFor('/tools/rustrak/', '/tools/rustrak/')).toBe(
      '/tools/rustrak',
    );
  });

  it('is empty at the root', () => {
    expect(basePathFor('/', '/projects')).toBe('');
    expect(basePathFor(undefined, '/projects')).toBe('');
  });

  it('is empty on a page opened without the prefix', () => {
    expect(basePathFor('/rustrak/', '/projects')).toBe('');
    expect(basePathFor('/rustrak/', '/rustrakx')).toBe('');
  });
});

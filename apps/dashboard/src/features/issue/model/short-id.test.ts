import { describe, expect, it } from 'vitest';
import { asShortId } from './short-id';

describe('asShortId', () => {
  it('reads a short id as the issue shows it, whatever the case and spaces', () => {
    expect(asShortId(' api-123 ')).toBe('API-123');
    expect(asShortId('MY-API-7')).toBe('MY-API-7');
  });

  it('reads the number in decimal, as the server does, so leading zeros go', () => {
    expect(asShortId('API-007')).toBe('API-7');
    expect(asShortId('API-0')).toBe('API-0');
  });

  it('is null for text that is not a short id', () => {
    for (const text of [
      '',
      'API',
      'API-',
      '-12',
      'API-12a',
      'TypeError: x-1',
    ]) {
      expect(asShortId(text)).toBeNull();
    }
  });
});

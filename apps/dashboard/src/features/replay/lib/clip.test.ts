import { describe, expect, it } from 'vitest';
import { clipStart } from './clip';

describe('clipStart', () => {
  it('opens five seconds before the moment', () => {
    expect(clipStart(1_000, 60_000, 31_000)).toBe(25_000);
  });

  it('opens at the start when the moment is in the first seconds', () => {
    expect(clipStart(1_000, 60_000, 3_000)).toBe(0);
  });

  it('opens on the last seconds when the moment came after the recording', () => {
    expect(clipStart(1_000, 21_000, 90_000)).toBe(15_000);
  });
});

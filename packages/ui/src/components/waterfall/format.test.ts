import { describe, expect, it } from 'vitest';
import { formatSpanDuration } from './format';

describe('formatSpanDuration', () => {
  it('picks the unit that reads', () => {
    expect(formatSpanDuration(0.25)).toBe('250 µs');
    expect(formatSpanDuration(4.25)).toBe('4.3 ms');
    expect(formatSpanDuration(42.4)).toBe('42 ms');
    expect(formatSpanDuration(1500)).toBe('1.50 s');
    expect(formatSpanDuration(1_234_560)).toBe('1,234.56 s');
  });

  it('writes the number the reader’s way', () => {
    expect(formatSpanDuration(1270, 'fr')).toBe('1,27 s');
    expect(formatSpanDuration(4.25, 'fr')).toBe('4,3 ms');
    // French groups thousands with a narrow no-break space.
    expect(formatSpanDuration(295_030, 'fr')).toBe('295,03 s');
    expect(formatSpanDuration(1_234_560, 'fr')).toBe('1 234,56 s');
    expect(formatSpanDuration(1270, 'en')).toBe('1.27 s');
  });
});

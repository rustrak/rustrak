import type { Product } from '@rustrak/client';
import { describe, expect, it } from 'vitest';
import { inSavedSlots, keepsProduct, orderedProducts } from './products';

describe('orderedProducts', () => {
  it('puts the saved order first and the rest after, in default order', () => {
    expect(orderedProducts(['logs', 'issues'])).toEqual([
      'logs',
      'issues',
      'feedback',
      'performance',
      'metrics',
      'releases',
      'replays',
      'agents',
      'crons',
    ]);
  });

  it('drops duplicates from the saved order', () => {
    expect(
      orderedProducts(['logs', 'logs']).filter((p) => p === 'logs'),
    ).toHaveLength(1);
  });
});

describe('keepsProduct', () => {
  it('always keeps issues', () => {
    expect(keepsProduct(['issues'], 'issues')).toBe(true);
  });

  it('turns agents off with performance', () => {
    expect(keepsProduct(['performance'], 'agents')).toBe(false);
    expect(keepsProduct([], 'agents')).toBe(true);
  });
});

describe('inSavedSlots', () => {
  const saved = orderedProducts(['agents', 'performance']);

  it('keeps the order across groups when nothing moved', () => {
    const grouped = [...saved].sort((a, b) =>
      a === 'performance' ? -1 : b === 'performance' ? 1 : 0,
    );
    expect(inSavedSlots(grouped, saved)).toEqual(saved);
  });

  it('moves only the products of the group that was reordered', () => {
    const grouped: Product[] = saved.filter((p) => p !== 'logs');
    grouped.splice(grouped.indexOf('performance'), 0, 'logs');
    const next = inSavedSlots(grouped, saved);
    expect(next.indexOf('agents')).toBeLessThan(next.indexOf('performance'));
    expect(next.indexOf('logs')).toBeLessThan(next.indexOf('performance'));
  });
});

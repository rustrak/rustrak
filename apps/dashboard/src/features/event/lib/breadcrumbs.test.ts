import { describe, expect, it } from 'vitest';
import { META } from '@/shared/lib/meta';
import { groupConsecutiveBreadcrumbs } from './breadcrumbs';

describe('groupConsecutiveBreadcrumbs', () => {
  it('keeps apart crumbs that read the same but were scrubbed differently', () => {
    const plain = { category: 'auth', message: '[Filtered]' };
    const scrubbed = {
      ...plain,
      [META]: { message: { '': { rem: [['@password:filter', 's', 0, 10]] } } },
    };
    expect(
      groupConsecutiveBreadcrumbs([plain, scrubbed]).map((g) => g.count),
    ).toEqual([1, 1]);
    expect(
      groupConsecutiveBreadcrumbs([scrubbed, { ...scrubbed }]).map(
        (g) => g.count,
      ),
    ).toEqual([2]);
    expect(
      groupConsecutiveBreadcrumbs([plain, { ...plain }]).map((g) => g.count),
    ).toEqual([2]);
  });
});

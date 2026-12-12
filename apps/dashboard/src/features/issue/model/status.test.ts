import { describe, expect, it } from 'vitest';
import { toggleArchive } from './status';

// Sentry's Archive button: until escalating, so the issue comes back by
// itself when it gets worse; archived again, it is unarchived.
describe('toggleArchive', () => {
  it('archives until escalating', () => {
    expect(toggleArchive('unresolved')).toEqual({
      status: 'ignored',
      substatus: 'archived_until_escalating',
    });
    expect(toggleArchive('resolved')).toEqual({
      status: 'ignored',
      substatus: 'archived_until_escalating',
    });
  });

  it('unarchives an archived issue', () => {
    expect(toggleArchive('ignored')).toEqual({ status: 'unresolved' });
  });
});

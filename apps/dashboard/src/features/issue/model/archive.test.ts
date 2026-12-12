import type { MenuAction } from '@rustrak/ui';
import { describe, expect, it, vi } from 'vitest';
import { archiveActions } from './archive';

const t = (key: string, values?: Record<string, unknown>) =>
  values ? `${key}:${JSON.stringify(values)}` : key;

/** The action at `path` of ids, folder by folder. */
function at(actions: MenuAction[], ...path: string[]): MenuAction {
  const [id, ...rest] = path;
  const found = actions.find((a) => a.id === id);
  if (!found) throw new Error(`no ${id}`);
  return rest.length ? at(found.items ?? [], ...rest) : found;
}

// Sentry's Archive menu (`components/actions/archive.tsx`).
describe('archiveActions', () => {
  const apply = vi.fn();
  const actions = archiveActions(t, apply);

  it('offers Sentry options in its order', () => {
    expect(actions.map((a) => a.id)).toEqual([
      'until-escalating',
      'forever',
      'for',
      'until-reoccur',
      'until-affect',
    ]);
    expect(at(actions, 'for').items?.length).toBe(5);
    expect(at(actions, 'until-reoccur').items?.length).toBe(6);
    expect(at(actions, 'until-affect', 'until-affect-10').items?.length).toBe(
      4,
    );
  });

  it.each([
    [
      ['until-escalating'],
      { status: 'ignored', substatus: 'archived_until_escalating' },
    ],
    [['forever'], { status: 'ignored', substatus: 'archived_forever' }],
    [
      ['for', 'for-120'],
      { status: 'ignored', statusDetails: { ignoreDuration: 120 } },
    ],
    [
      ['until-reoccur', 'until-reoccur-100', 'until-reoccur-100-now'],
      { status: 'ignored', statusDetails: { ignoreCount: 100 } },
    ],
    [
      ['until-reoccur', 'until-reoccur-10', 'until-reoccur-10-1440'],
      {
        status: 'ignored',
        statusDetails: { ignoreCount: 10, ignoreWindow: 1440 },
      },
    ],
    [
      ['until-affect', 'until-affect-1000', 'until-affect-1000-60'],
      {
        status: 'ignored',
        statusDetails: { ignoreUserCount: 1000, ignoreUserWindow: 60 },
      },
    ],
  ])('%j sends %j', (path, change) => {
    apply.mockClear();
    at(actions, ...path).onSelect?.();
    expect(apply).toHaveBeenCalledWith(change);
  });

  it('names durations as Sentry does', () => {
    expect(at(actions, 'for').items?.map((a) => a.label)).toEqual([
      'archiveMenu.minutes:{"count":30}',
      'archiveMenu.hours:{"count":2}',
      'archiveMenu.hours:{"count":6}',
      'archiveMenu.days:{"count":1}',
      'archiveMenu.weeks:{"count":1}',
    ]);
  });
});

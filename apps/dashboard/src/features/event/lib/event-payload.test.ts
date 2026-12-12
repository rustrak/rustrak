import { describe, expect, it } from 'vitest';
import { isNonEmpty, readEventPayload } from './event-payload';

describe('isNonEmpty', () => {
  it('is true for a record with keys', () => {
    expect(isNonEmpty({ react: '19.0.0' })).toBe(true);
  });

  it('is false for an empty or missing record', () => {
    expect(isNonEmpty({})).toBe(false);
    expect(isNonEmpty(undefined)).toBe(false);
  });

  it('is false for a record the SDK sent as null', () => {
    const payload = JSON.parse('{"extra": null}') as {
      extra?: Record<string, unknown>;
    };
    expect(isNonEmpty(payload.extra)).toBe(false);
  });
});

// #745: Relay moves a key `user` does not define into `user.data`, and
// Sentry's User card lists those as `data.<key>`. Events stored before the
// server did the same still carry them at the top level.
describe('user context', () => {
  const tenantInfo = { tenantId: 'test-tenant', roles: ['viewer'] };

  it('lists user.data keys as data.<key> after the known fields', () => {
    const { user, has } = readEventPayload({
      user: { id: 'test-user', email: 'a@example.com', data: { tenantInfo } },
    });
    expect(has.user).toBe(true);
    expect(user).toEqual([
      { key: 'id', value: 'test-user' },
      { key: 'email', value: 'a@example.com' },
      { key: 'data.tenantInfo', value: tenantInfo },
    ]);
  });

  it('lists a custom key stored at the top level the same way', () => {
    const { user } = readEventPayload({
      user: { id: 'test-user', tenantInfo },
    });
    expect(user).toEqual([
      { key: 'id', value: 'test-user' },
      { key: 'data.tenantInfo', value: tenantInfo },
    ]);
  });

  // Events stored before the server dropped a `data` that is not an object,
  // as Relay does, can still carry one.
  it('ignores a stored user.data that is not an object', () => {
    const { user } = readEventPayload({ user: { id: 'u', data: 'pro' } });
    expect(user).toEqual([{ key: 'id', value: 'u' }]);
  });

  it('has no user when every field is empty', () => {
    const { user, has } = readEventPayload({ user: { id: null, data: {} } });
    expect(user).toEqual([]);
    expect(has.user).toBe(false);
  });
});

// The Context section is one card per group, the same cards a log's
// attributes use: the user first, every context in the order sent, then the
// packages, sorted.
describe('context groups', () => {
  it('lists the user, each context and the packages as groups', () => {
    const { contextGroups } = readEventPayload({
      user: { id: 'test-user', data: { tenantInfo: { roles: ['viewer'] } } },
      contexts: { os: { name: 'macOS' }, app: { flags: { beta: true } } },
      modules: { react: '19.0.0', '@sentry/react': '11.8.0' },
    });
    expect(contextGroups).toEqual([
      {
        id: 'user',
        name: 'user',
        attributes: [
          { key: 'id', value: 'test-user' },
          { key: 'data.tenantInfo', value: { roles: ['viewer'] } },
        ],
      },
      {
        id: 'context:os',
        name: 'os',
        attributes: [{ key: 'name', value: 'macOS' }],
      },
      {
        id: 'context:app',
        name: 'app',
        attributes: [{ key: 'flags', value: { beta: true } }],
      },
      {
        id: 'modules',
        name: 'modules',
        attributes: [
          { key: '@sentry/react', value: '11.8.0' },
          { key: 'react', value: '19.0.0' },
        ],
      },
    ]);
  });

  // A context may be called `user` or `modules` too; it stays its own card.
  it('keeps a context named like the user or the packages apart', () => {
    const { contextGroups } = readEventPayload({
      user: { id: 'u' },
      contexts: { user: { plan: 'pro' } },
    });
    expect(contextGroups.map((g) => g.id)).toEqual(['user', 'context:user']);
  });

  it('has no groups for an event with none of them', () => {
    expect(readEventPayload({}).contextGroups).toEqual([]);
  });
});

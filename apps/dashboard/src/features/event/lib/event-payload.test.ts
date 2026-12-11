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

  it('has no user when every field is empty', () => {
    const { user, has } = readEventPayload({ user: { id: null, data: {} } });
    expect(user).toEqual([]);
    expect(has.user).toBe(false);
  });
});

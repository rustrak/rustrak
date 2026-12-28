import { describe, expect, it } from 'vitest';
import { META, nodeOf } from '@/shared/lib/meta';
import {
  isNonEmpty,
  keyValueRows,
  readEventPayload,
  requestScrubbed,
} from './event-payload';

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

const rem = (rule: string) => ({ '': { rem: [[rule, 'x']] } });

describe('readEventPayload with _meta', () => {
  it('finds what scrubbing recorded for each context and user value', () => {
    const payload = readEventPayload({
      user: { id: '1', email: null, data: { token: null } },
      contexts: { app: { secret: null, name: 'web' } },
      _meta: {
        user: {
          email: rem('@email'),
          data: { token: rem('@password:filter') },
        },
        contexts: { app: { secret: rem('project:0') } },
      },
    });
    const user = payload.contextGroups.find((g) => g.id === 'user');
    // Taken out, they are still listed, to read `<redacted>`.
    expect(
      user?.attributes.map((a) => [a.key, nodeOf(a.meta)?.rem?.[0]?.[0]]),
    ).toEqual([
      ['id', undefined],
      ['email', '@email'],
      ['data.token', '@password:filter'],
    ]);
    const app = payload.contextGroups.find((g) => g.id === 'context:app');
    expect(
      nodeOf(app?.attributes.find((a) => a.key === 'secret')?.meta)
        ?.rem?.[0]?.[0],
    ).toBe('project:0');
    expect(app?.attributes.find((a) => a.key === 'name')?.meta).toBeUndefined();
  });
});

describe('readEventPayload with _meta, on what is shown in parts', () => {
  const payload = readEventPayload({
    exception: {
      values: [
        {
          type: 'E',
          value: null,
          stacktrace: {
            frames: [{ function: 'f', vars: { pw: '[Filtered]' } }],
          },
        },
      ],
    },
    threads: {
      values: [{ id: 1, stacktrace: { frames: [{ vars: { token: 'x' } }] } }],
    },
    breadcrumbs: {
      values: [{ message: 'a' }, { message: 'b' }],
    },
    tags: { secret: null, card: 'ab**', env: 'prod', empty: null },
    _meta: {
      exception: {
        values: {
          0: {
            value: rem('project:drop'),
            stacktrace: {
              frames: { 0: { vars: { pw: rem('@password:filter') } } },
            },
          },
        },
      },
      threads: {
        values: {
          0: { stacktrace: { frames: { 0: { vars: { token: rem('t') } } } } },
        },
      },
      breadcrumbs: { values: { 1: { message: rem('crumb') } } },
      tags: { secret: rem('project:drop'), card: rem('project:digits') },
    },
  });

  it('gives each exception, frame and crumb what was recorded for it', () => {
    const exc = payload.exception?.values?.[0];
    expect(nodeOf(exc?.[META]?.value as never)?.rem?.[0]?.[0]).toBe(
      'project:drop',
    );
    expect(
      nodeOf(
        (exc?.stacktrace?.frames?.[0]?.[META]?.vars as Record<string, never>)
          ?.pw,
      )?.rem?.[0]?.[0],
    ).toBe('@password:filter');
    expect(payload.threads[0]?.stacktrace?.frames?.[0]?.[META]?.vars).toEqual({
      token: rem('t'),
    });
    expect(payload.breadcrumbs.map((c) => c[META])).toEqual([
      undefined,
      { message: rem('crumb') },
    ]);
  });

  it('leaves it out of what is copied as JSON', () => {
    expect(JSON.stringify(payload.exception)).not.toContain('rem');
    expect(JSON.stringify(payload.threads)).not.toContain('rem');
    expect(JSON.stringify(payload.breadcrumbs)).not.toContain('rem');
  });

  it('keeps a tag taken out, and only that one', () => {
    expect(payload.tags).toEqual({ secret: '', card: 'ab**', env: 'prod' });
    expect(nodeOf(payload.tagsMeta?.secret as never)?.rem?.[0]?.[0]).toBe(
      'project:drop',
    );
  });
});

describe('keyValueRows', () => {
  it('reads headers sent as an object or as pairs, each with its place', () => {
    expect(keyValueRows({ Accept: '*/*' })).toEqual([
      { key: 'Accept', value: '*/*', at: ['Accept'] },
    ]);
    expect(
      keyValueRows([
        ['Accept', '*/*'],
        ['Authorization', '[Filtered]'],
      ]),
    ).toEqual([
      { key: 'Accept', value: '*/*', at: [0, 1] },
      { key: 'Authorization', value: '[Filtered]', at: [1, 1] },
    ]);
    expect(keyValueRows(undefined)).toEqual([]);
    expect(keyValueRows([['only-a-key'], 'junk'])).toEqual([]);
  });
});

describe('what an SDK annotated without scrubbing', () => {
  it('does not keep a null tag or user field it only reported', () => {
    const err = { '': { err: ['invalid_data'] } };
    const payload = readEventPayload({
      tags: { foo: null, env: 'prod' },
      user: { id: '1', email: null },
      _meta: { tags: { foo: err }, user: { email: err } },
    });
    expect(payload.tags).toEqual({ env: 'prod' });
    expect(payload.user.map((a) => a.key)).toEqual(['id']);
  });
});

describe('requestScrubbed', () => {
  const removed = { '': { rem: [['r', 'x']] } };
  it('counts what the Request section shows, its body and cookies too', () => {
    expect(requestScrubbed({ data: removed })).toBe(true);
    expect(requestScrubbed({ cookies: { sessionid: removed } })).toBe(true);
    expect(requestScrubbed({ fragment: removed })).toBe(true);
    expect(requestScrubbed({ inferred_content_type: removed })).toBe(false);
    expect(requestScrubbed({ url: removed })).toBe(true);
    expect(requestScrubbed({ env: { REMOTE_ADDR: removed } })).toBe(true);
    expect(requestScrubbed({ url: { '': { err: ['x'] } } })).toBe(false);
    expect(requestScrubbed(undefined)).toBe(false);
  });
});

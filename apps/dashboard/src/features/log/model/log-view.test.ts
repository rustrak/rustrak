import { describe, expect, it } from 'vitest';
import {
  attributeGroups,
  attributeQuery,
  attributeVariants,
  matchParts,
  volumeBars,
} from './log-view';

describe('volumeBars', () => {
  it('folds fatal into error and trace into debug', () => {
    expect(
      volumeBars([
        {
          bucket: '2026-10-26T10:00:00Z',
          trace: 1,
          debug: 2,
          info: 3,
          warn: 4,
          error: 5,
          fatal: 6,
        },
      ]),
    ).toEqual([
      {
        t: Date.parse('2026-10-26T10:00:00Z'),
        debug: 3,
        info: 3,
        warn: 4,
        error: 11,
      },
    ]);
  });
});

describe('matchParts', () => {
  it('takes out a quoted attribute term whole, escaped quotes and all', () => {
    expect(
      matchParts('request timeout', 'service:"say \\"hi\\" now" timeout'),
    ).toEqual([
      { text: 'request ', match: false },
      { text: 'timeout', match: true },
    ]);
  });

  it('keeps an empty attribute term in the needle, as the server searches it', () => {
    expect(matchParts('got service:[] back', 'service:[]')).toEqual([
      { text: 'got ', match: false },
      { text: 'service:[]', match: true },
      { text: ' back', match: false },
    ]);
  });

  it('marks only the message text, not the attribute filters', () => {
    expect(
      matchParts('login timeout', 'service:"auth api" timeout tenant:1'),
    ).toEqual([
      { text: 'login ', match: false },
      { text: 'timeout', match: true },
    ]);
  });

  it('marks every match, ignoring case', () => {
    expect(matchParts('Payment failed, payment retried', 'PAYMENT')).toEqual([
      { text: 'Payment', match: true },
      { text: ' failed, ', match: false },
      { text: 'payment', match: true },
      { text: ' retried', match: false },
    ]);
  });

  it('takes the query literally and leaves blank queries alone', () => {
    expect(matchParts('a.b axb', '.')).toEqual([
      { text: 'a', match: false },
      { text: '.', match: true },
      { text: 'b axb', match: false },
    ]);
    expect(matchParts('text', '  ')).toEqual([{ text: 'text', match: false }]);
  });

  it('marks the match itself when a letter before it lowercases longer', () => {
    // `İ` lowercases to two code units, which shifted every later position.
    expect(matchParts('İ error', 'error')).toEqual([
      { text: 'İ ', match: false },
      { text: 'error', match: true },
    ]);
  });
});

describe('attributeGroups', () => {
  it('groups attributes by namespace, unwrapping typed values', () => {
    expect(
      attributeGroups({
        'sentry.sdk.name': { value: 'sentry.javascript', type: 'string' },
        'sentry.environment': { value: 'production', type: 'string' },
        'user.id': { value: 42, type: 'integer' },
        orderId: { value: 'A-7', type: 'string' },
        raw: [1, 2],
      }),
    ).toEqual([
      {
        name: '',
        attributes: [
          { key: 'orderId', value: 'A-7' },
          { key: 'raw', value: '[1,2]' },
        ],
      },
      {
        name: 'sentry',
        attributes: [
          { key: 'sentry.environment', value: 'production' },
          { key: 'sentry.sdk.name', value: 'sentry.javascript' },
        ],
      },
      { name: 'user', attributes: [{ key: 'user.id', value: '42' }] },
    ]);
  });

  it('has no groups without attributes', () => {
    expect(attributeGroups(null)).toEqual([]);
    expect(attributeGroups({})).toEqual([]);
  });
});

describe('attributeVariants', () => {
  it('filters each type as Sentry does, leaving the bar its own fields', () => {
    expect(
      attributeVariants([
        { key: 'service', type: 'string' },
        { key: 'tenant_id', type: 'number' },
        { key: 'is_retry', type: 'boolean' },
        { key: 'level', type: 'string' },
      ]),
    ).toEqual({ service: 'options', tenant_id: 'range', is_retry: 'options' });
  });
});

describe('attributeQuery', () => {
  const variants = attributeVariants([
    { key: 'service', type: 'string' },
    { key: 'tenant_id', type: 'number' },
  ]);

  it('writes the filters first and the message search as typed', () => {
    expect(
      attributeQuery(
        [
          { id: 'service', value: ['auth api'] },
          { id: 'tenant_id', value: [500, null] },
          { id: 'level', value: ['error'] },
        ],
        'card declined',
        variants,
      ),
    ).toBe('service:"auth api" tenant_id:500.. card declined');
  });

  it('writes several picks as one list, which the server reads as OR', () => {
    expect(
      attributeQuery(
        [{ id: 'service', value: ['auth api', 'payment-api'] }],
        '',
        variants,
      ),
    ).toBe('service:"auth api,payment-api"');
  });

  it('quotes a picked string, so it is never read as a range, a comparison or a list', () => {
    expect(
      attributeQuery(
        [{ id: 'service', value: ['10..20', '>1000', '[foo]'] }],
        '',
        variants,
      ),
    ).toBe('service:"10..20,>1000,[foo]"');
  });

  it('is empty with nothing asked', () => {
    expect(attributeQuery([], '', variants)).toBeUndefined();
  });
});

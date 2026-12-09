import { describe, expect, it } from 'vitest';
import {
  attributeQuery,
  attributeVariants,
  matchParts,
  messageParts,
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

describe('messageParts', () => {
  it.each(['', '\u001b[0m', '\u001b[2K', '\u001bPpayload\u001b\\'])(
    'leaves no parts for the list to draw for %j',
    (message) => {
      expect(messageParts(message, '')).toEqual([]);
      expect(messageParts(message, 'payload')).toEqual([]);
    },
  );

  it('draws a message without escapes as the match parts it already was', () => {
    expect(messageParts('payment failed', 'FAILED')).toEqual([
      { text: 'payment ', match: false, style: {}, offset: 0 },
      { text: 'failed', match: true, style: {}, offset: 8 },
    ]);
  });

  it('keeps the colour of each run on the parts it covers', () => {
    expect(messageParts('\u001b[31merror\u001b[0m: boom', '')).toEqual([
      {
        text: 'error',
        match: false,
        style: { color: 'var(--sev-error-fg)' },
        offset: 0,
      },
      { text: ': boom', match: false, style: {}, offset: 5 },
    ]);
  });

  it('finds a match the colours split in two', () => {
    // `error:` is one word to the reader though the colour changes after it.
    expect(messageParts('\u001b[31merror\u001b[0m: paid', 'error:')).toEqual([
      {
        text: 'error',
        match: true,
        style: { color: 'var(--sev-error-fg)' },
        offset: 0,
      },
      { text: ':', match: true, style: {}, offset: 5 },
      { text: ' paid', match: false, style: {}, offset: 6 },
    ]);
  });

  it('strips the escapes when the whole message shares one colour', () => {
    // One span is also the fully-coloured case, and its text is what the
    // reader sees: the escapes must not come back through the fast path.
    expect(messageParts('\u001b[31merror\u001b[0m', '')).toEqual([
      {
        text: 'error',
        match: false,
        style: { color: 'var(--sev-error-fg)' },
        offset: 0,
      },
    ]);
  });

  it('marks a match in a fully coloured message without its escapes', () => {
    // Two runs here: the red word, then the default-coloured rest.
    expect(messageParts('\u001b[31merror\u001b[0m: boom', 'boom')).toEqual([
      {
        text: 'error',
        match: false,
        style: { color: 'var(--sev-error-fg)' },
        offset: 0,
      },
      { text: ': ', match: false, style: {}, offset: 5 },
      { text: 'boom', match: true, style: {}, offset: 7 },
    ]);
  });

  it('gives every part an offset that tells it apart', () => {
    const parts = messageParts('\u001b[32mok\u001b[0m ok', 'ok');
    expect(parts.map((part) => part.offset)).toEqual([0, 2, 3]);
  });
});

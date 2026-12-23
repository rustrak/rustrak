import { describe, expect, it } from 'vitest';
import { stripAnsi } from '@/shared/lib/ansi';
import {
  chunksOf,
  metaAt,
  metaTreeAt,
  nodeOf,
  remarkOf,
} from '@/shared/lib/meta';

const event = {
  extra: { order: 'ab**cd***' },
  _meta: {
    extra: {
      order: {
        '': {
          rem: [
            ['project:0', 'm', 2, 4],
            ['project:0', 'm', 6, 9],
          ],
          len: 9,
        },
      },
    },
    request: {
      headers: {
        '1': { '1': { '': { rem: [['@bearer:filter', 's', 0, 10]] } } },
      },
    },
  },
};

describe('metaAt', () => {
  it('finds the annotation of the value at a path', () => {
    expect(metaAt(event, ['extra', 'order'])?.rem).toHaveLength(2);
    expect(metaAt(event, ['request', 'headers', 1, 1])?.rem?.[0]?.[0]).toBe(
      '@bearer:filter',
    );
  });

  it('finds nothing where nothing was scrubbed', () => {
    expect(metaAt(event, ['extra', 'plan'])).toBeUndefined();
    expect(metaAt(event, ['extra'])).toBeUndefined();
    expect(metaAt({}, ['extra', 'order'])).toBeUndefined();
  });
});

describe('chunksOf', () => {
  it('splits a value into its text and what each rule put in', () => {
    expect(chunksOf('ab**cd***', metaAt(event, ['extra', 'order']))).toEqual([
      { text: 'ab' },
      { text: '**', remark: { rule: 'project:0', kind: 'm' } },
      { text: 'cd' },
      { text: '***', remark: { rule: 'project:0', kind: 'm' } },
    ]);
  });

  it('counts ranges in bytes, as the server writes them', () => {
    const meta = {
      rem: [['@password:filter', 's', 5, 15]] as [
        string,
        string,
        number,
        number,
      ][],
    };
    expect(chunksOf('ñé [Filtered]', meta)).toEqual([
      { text: 'ñé ' },
      { text: '[Filtered]', remark: { rule: '@password:filter', kind: 's' } },
    ]);
  });

  it('marks the whole value when a remark has no range', () => {
    const meta = { rem: [['@password:filter', 's']] as [string, string][] };
    expect(chunksOf('a=1&password=[Filtered]', meta)).toEqual([
      {
        text: 'a=1&password=[Filtered]',
        remark: { rule: '@password:filter', kind: 's' },
      },
    ]);
  });

  it('leaves a value with no annotation alone', () => {
    expect(chunksOf('plain', undefined)).toEqual([{ text: 'plain' }]);
  });
});

describe('remarkOf', () => {
  it('says where the rule was set, as Sentry does', () => {
    expect(remarkOf({ rule: 'project:0', kind: 'm' })).toEqual({
      method: 'masked',
      source: 'project',
    });
    expect(remarkOf({ rule: 'organization:7', kind: 'x' })).toEqual({
      method: 'removed',
      source: 'instance',
    });
    expect(remarkOf({ rule: '@password:filter', kind: 's' })).toEqual({
      method: 'replaced',
      source: 'project',
    });
    expect(remarkOf({ rule: 'x', kind: 'p' }).method).toBe('pseudonymized');
  });
});

describe('metaTreeAt', () => {
  it('reaches a nested value from the annotations of the row that holds it', () => {
    const tree = metaTreeAt(event._meta, ['request', 'headers']);
    expect(nodeOf(metaTreeAt(tree, [1, 1]))?.rem?.[0]?.[0]).toBe(
      '@bearer:filter',
    );
    expect(nodeOf(metaTreeAt(tree, [0, 1]))).toBeUndefined();
    expect(nodeOf(tree)).toBeUndefined();
  });
});

describe('what an SDK may send as _meta', () => {
  it('keeps only remarks that are remarks', () => {
    expect(nodeOf({ '': { rem: 'oops' } })?.rem).toEqual([]);
    expect(
      nodeOf({ '': { rem: [['r', 'x'], 'bad', [1, 's'], ['q', 's', 0, 2]] } })
        ?.rem,
    ).toEqual([
      ['r', 'x'],
      ['q', 's', 0, 2],
    ]);
    expect(nodeOf({ '': 'junk' })).toBeUndefined();
    // Read off it, no text breaks.
    expect(chunksOf('ok', nodeOf({ '': { rem: 'oops' } }))).toEqual([
      { text: 'ok' },
    ]);
  });
});

describe('chunksOf on colored text', () => {
  it('cuts by the stored bytes, then cleans each piece', () => {
    const text = '\u001b[31mcard [Filtered]\u001b[0m';
    const meta = { rem: [['@creditcard:filter', 's', 10, 20]] as never };
    expect(chunksOf(text, meta, stripAnsi)).toEqual([
      { text: 'card ' },
      {
        text: '[Filtered]',
        remark: { rule: '@creditcard:filter', kind: 's' },
      },
    ]);
  });
});

describe('chunksOf with ranges that do not fit', () => {
  it('skips a range past the text and marks the ones that fit', () => {
    // An SDK's remark on the text it sent, then the server's on what it
    // replaced it with.
    const meta = {
      rem: [
        ['sdk', 's', 0, 20],
        ['@password:filter', 's', 0, 10],
      ] as never,
    };
    expect(chunksOf('[Filtered]', meta)).toEqual([
      { text: '[Filtered]', remark: { rule: '@password:filter', kind: 's' } },
    ]);
  });

  it('skips a range that cuts a character in two', () => {
    const meta = {
      rem: [
        ['sdk', 's', 0, 1],
        ['@password:filter', 's', 0, 2],
      ] as never,
    };
    expect(chunksOf('é', meta)).toEqual([
      { text: 'é', remark: { rule: '@password:filter', kind: 's' } },
    ]);
  });

  it('leaves the text as it is when cleaning its pieces would garble it', () => {
    // A mask inside a color code: cleaned piece by piece, `**m` would show.
    const text = '\u001b[**mhello\u001b[0m';
    const meta = { rem: [['project:0', 'm', 2, 4]] as never };
    expect(
      chunksOf(text, meta, stripAnsi)
        .map((c) => c.text)
        .join(''),
    ).toBe(text);
  });
});

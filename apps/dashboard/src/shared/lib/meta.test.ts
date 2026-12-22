import { describe, expect, it } from 'vitest';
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

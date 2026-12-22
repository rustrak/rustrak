import { describe, expect, it } from 'vitest';
import {
  applyCompletion,
  completions,
  type EditableRule,
  eventIdOf,
  faultOf,
  hasCaptureGroups,
  readRules,
  ruleFromForm,
  writeRules,
} from './scrubbing-rules';

const config = (value: unknown) => JSON.stringify(value);

describe('readRules', () => {
  it('reads built-in rules by their type and method', () => {
    expect(
      readRules(
        config({ applications: { $string: ['@email:mask', '@usssn:remove'] } }),
      ),
    ).toEqual([
      {
        kind: 'editable',
        source: '$string',
        type: 'email',
        method: 'mask',
        ruleId: '@email:mask',
      },
      {
        kind: 'editable',
        source: '$string',
        type: 'us_ssn',
        method: 'remove',
        ruleId: '@usssn:remove',
      },
    ]);
  });

  it('reads own rules, a pattern replacing its first group too', () => {
    expect(
      readRules(
        config({
          rules: {
            0: {
              type: 'pattern',
              pattern: 'ORD-(\\d+)',
              replaceGroups: [1],
              redaction: { method: 'replace', text: '[order]' },
            },
            1: { type: 'ip', redaction: { method: 'hash' } },
          },
          applications: { 'extra.note': ['0'], $string: ['1'] },
        }),
      ),
    ).toEqual([
      {
        kind: 'editable',
        source: 'extra.note',
        type: 'pattern',
        method: 'replace',
        pattern: 'ORD-(\\d+)',
        replaceCaptured: true,
        placeholder: '[order]',
        ruleId: '0',
      },
      {
        kind: 'editable',
        source: '$string',
        type: 'ip',
        method: 'hash',
        ruleId: '1',
      },
    ]);
  });

  it('keeps, as they are, the rules the editor cannot show', () => {
    expect(
      readRules(
        config({
          rules: {
            both: { type: 'multiple', rules: ['@ip', '@mac'] },
            groups: {
              type: 'pattern',
              pattern: '(a)(b)',
              replaceGroups: [2],
              redaction: { method: 'remove' },
            },
          },
          applications: { $string: ['both', '@common', 'groups'] },
        }),
      ),
    ).toEqual([
      { kind: 'kept', source: '$string', ruleId: 'both' },
      { kind: 'kept', source: '$string', ruleId: '@common' },
      { kind: 'kept', source: '$string', ruleId: 'groups' },
    ]);
  });

  it('reads no rules from no config', () => {
    expect(readRules(null)).toEqual([]);
    expect(readRules('')).toEqual([]);
  });
});

describe('writeRules', () => {
  it('writes each rule as its own, numbered, as Sentry does', () => {
    const written = writeRules(
      [
        {
          kind: 'editable',
          source: 'extra.note',
          type: 'pattern',
          method: 'replace',
          pattern: 'ORD-(\\d+)',
          replaceCaptured: true,
          placeholder: '[order]',
        },
        { kind: 'editable', source: '$string', type: 'email', method: 'mask' },
        {
          kind: 'editable',
          source: '$string',
          type: 'anything',
          method: 'replace',
        },
        {
          kind: 'editable',
          source: '$string',
          type: 'pattern',
          method: 'remove',
          pattern: 'x',
          replaceCaptured: false,
        },
      ],
      null,
    );
    expect(JSON.parse(written)).toEqual({
      rules: {
        0: {
          type: 'pattern',
          pattern: 'ORD-(\\d+)',
          redaction: { method: 'replace', text: '[order]' },
          replaceGroups: [1],
        },
        1: { type: 'email', redaction: { method: 'mask' } },
        2: { type: 'anything', redaction: { method: 'replace' } },
        3: { type: 'pattern', pattern: 'x', redaction: { method: 'remove' } },
      },
      applications: { 'extra.note': ['0'], $string: ['1', '2', '3'] },
    });
  });

  it('writes the kept rules back, and what they name, under their own ids', () => {
    const original = config({
      rules: {
        0: { type: 'ip', redaction: { method: 'hash' } },
        alias: { type: 'alias', rule: 'inner' },
        inner: { type: 'redact_pair', keyPattern: 'secret' },
        unused: { type: 'email', redaction: { method: 'mask' } },
      },
      applications: { $string: ['alias', '0'], 'extra.a': ['@common'] },
    });
    const rules = readRules(original);
    rules.push({
      kind: 'editable',
      source: 'extra.b',
      type: 'uuid',
      method: 'mask',
    });
    expect(JSON.parse(writeRules(rules, original))).toEqual({
      rules: {
        alias: { type: 'alias', rule: 'inner' },
        inner: { type: 'redact_pair', keyPattern: 'secret' },
        0: { type: 'ip', redaction: { method: 'hash' } },
        1: { type: 'uuid', redaction: { method: 'mask' } },
      },
      applications: {
        $string: ['alias', '0'],
        'extra.a': ['@common'],
        'extra.b': ['1'],
      },
    });
  });

  it('keeps the id of every rule it did not change, so they run in the same order', () => {
    // Relay runs a selector's rules by id: renumbering `z` and `a` would
    // swap which of them matches first.
    const original = config({
      rules: {
        z: {
          type: 'pattern',
          pattern: 'ab',
          redaction: { method: 'replace', text: 'Z' },
        },
        a: {
          type: 'pattern',
          pattern: 'abc',
          redaction: { method: 'replace', text: 'A' },
        },
      },
      applications: { $string: ['z', 'a'], 'extra.e': ['@email:replace'] },
    });
    const rules = readRules(original);
    rules.push({
      kind: 'editable',
      source: 'extra.x',
      type: 'mac',
      method: 'mask',
    });
    expect(JSON.parse(writeRules(rules, original))).toEqual({
      rules: {
        z: {
          type: 'pattern',
          pattern: 'ab',
          redaction: { method: 'replace', text: 'Z' },
        },
        a: {
          type: 'pattern',
          pattern: 'abc',
          redaction: { method: 'replace', text: 'A' },
        },
        0: { type: 'mac', redaction: { method: 'mask' } },
      },
      // A built-in left alone keeps its own text, `[email]`.
      applications: {
        $string: ['z', 'a'],
        'extra.e': ['@email:replace'],
        'extra.x': ['0'],
      },
    });
  });

  it('takes any selector and any id, those an object already has too', () => {
    const original =
      '{"rules":{"__proto__":{"type":"redact_pair","keyPattern":"x"}},' +
      '"applications":{"$string":["__proto__"]}}';
    const rules = readRules(original);
    rules.push({
      kind: 'editable',
      source: 'constructor',
      type: 'ip',
      method: 'mask',
    });
    const written = JSON.parse(writeRules(rules, original));
    expect(Object.keys(written.rules).sort()).toEqual(['0', '__proto__']);
    expect(written.applications.constructor).toEqual(['0']);
  });

  it('skips an id a kept rule holds', () => {
    const original = config({
      rules: { 0: { type: 'multiple', rules: ['@ip'] } },
      applications: { $string: ['0'] },
    });
    const rules = readRules(original);
    rules.push({
      kind: 'editable',
      source: '$string',
      type: 'mac',
      method: 'mask',
    });
    expect(JSON.parse(writeRules(rules, original))).toEqual({
      rules: {
        0: { type: 'multiple', rules: ['@ip'] },
        1: { type: 'mac', redaction: { method: 'mask' } },
      },
      applications: { $string: ['0', '1'] },
    });
  });

  it('writes no rules as an empty string, which clears them', () => {
    expect(writeRules([], null)).toBe('');
  });
});

describe('faultOf', () => {
  it('puts a selector the server refused on the source', () => {
    expect(faultOf('invalid selector: missing ) in selector')).toEqual({
      field: 'source',
      reason: 'missing ) in selector',
    });
  });

  it('puts a pattern the server refused on the pattern, with its reason', () => {
    expect(
      faultOf('regex parse error:\n    (\n    ^\nerror: unclosed group'),
    ).toEqual({ field: 'pattern', reason: 'unclosed group' });
    expect(
      faultOf('Compiled regex exceeds size limit of 262144 bytes.'),
    ).toEqual({ field: 'pattern', tooLarge: true });
  });

  it('reads past the prefix the API puts on a validation error', () => {
    expect(faultOf('Validation error: invalid selector: x')).toEqual({
      field: 'source',
      reason: 'x',
    });
  });

  it('knows nothing of anything else', () => {
    expect(faultOf('expected value at line 1 column 1')).toBeUndefined();
  });
});

describe('completions', () => {
  const values = ['$string', 'password', 'extra.order', '$frame.vars.foo'];

  it('offers every selector and `!` in an empty source', () => {
    expect(completions('', values)).toEqual([...values, '!']);
  });

  it('narrows the selectors to the word being typed', () => {
    expect(completions('ORDE', values)).toEqual(['extra.order']);
    expect(completions('$string && !ex', values)).toEqual(['extra.order']);
  });

  it('offers the operators after a whole selector', () => {
    expect(completions('$string ', values)).toEqual(['&&', '||']);
    expect(completions('$string |', values)).toEqual(['||']);
  });

  it('reads a quoted key with a space as one word', () => {
    expect(
      completions("extra.'My C", ["extra.'My Custom Value'", '$http.cookies']),
    ).toEqual(["extra.'My Custom Value'"]);
    expect(completions("extra.'My Custom Value' ", values)).toEqual([
      '&&',
      '||',
    ]);
  });

  it('offers the selectors again after an operator', () => {
    expect(completions('$string && ', values)).toEqual([...values, '!']);
  });
});

describe('applyCompletion', () => {
  it('puts the choice in place of the word being typed', () => {
    expect(applyCompletion('$string && ex', 'extra.order')).toBe(
      '$string && extra.order',
    );
    expect(applyCompletion('$string && !ex', 'extra.order')).toBe(
      '$string && !extra.order',
    );
  });

  it('replaces a quoted key with a space whole', () => {
    expect(
      applyCompletion("$string && extra.'My C", "extra.'My Custom Value'"),
    ).toBe("$string && extra.'My Custom Value'");
  });

  it('leaves room after an operator, and none after `!`', () => {
    expect(applyCompletion('$string ', '&&')).toBe('$string && ');
    expect(applyCompletion('', '!')).toBe('!');
  });
});

describe('eventIdOf', () => {
  it('takes an event id with or without hyphens, in any case', () => {
    expect(eventIdOf(' 7FAB8C0B-1A9F-4D6B-9E3A-2C4D5E6F7A8B ')).toBe(
      '7fab8c0b1a9f4d6b9e3a2c4d5e6f7a8b',
    );
  });

  it('refuses anything else', () => {
    expect(eventIdOf('7fab8c0b')).toBeUndefined();
    expect(eventIdOf('zzab8c0b1a9f4d6b9e3a2c4d5e6f7a8b')).toBeUndefined();
  });
});

describe('hasCaptureGroups', () => {
  it('sees only a group that captures', () => {
    expect(hasCaptureGroups('ORD-(?:\\d+)')).toBe(false);
    expect(hasCaptureGroups('(?i)secret')).toBe(false);
    expect(hasCaptureGroups('a(?=b)(?<!c)')).toBe(false);
    expect(hasCaptureGroups('\\(\\d+\\)')).toBe(false);
    expect(hasCaptureGroups('[(]\\d+[)]')).toBe(false);
    expect(hasCaptureGroups('(?P<id>\\d+)')).toBe(true);
    expect(hasCaptureGroups('(?<id>\\d+)')).toBe(true);
    expect(hasCaptureGroups('[)](\\d+)')).toBe(true);
  });

  it('reads a class inside a class as part of it', () => {
    expect(hasCaptureGroups('[x[y]()]')).toBe(false);
    expect(hasCaptureGroups('[x[y]]()')).toBe(true);
    expect(hasCaptureGroups('[]()]')).toBe(false);
  });

  it('reads a class that holds an escaped bracket as one class', () => {
    expect(hasCaptureGroups('[\\[]([0-9]+)')).toBe(true);
  });

  it('sees a group in parentheses, as Sentry does', () => {
    expect(hasCaptureGroups('ORD-(\\d+)')).toBe(true);
    expect(hasCaptureGroups('ORD-\\d+')).toBe(false);
  });
});

describe('ruleFromForm', () => {
  it('keeps what the type and the method use, and nothing else', () => {
    const form = {
      method: 'mask' as const,
      type: 'email' as const,
      source: ' $string ',
      pattern: 'left over',
      replaceCaptured: true,
      placeholder: 'left over',
    };
    expect(ruleFromForm(form)).toEqual({
      kind: 'editable',
      method: 'mask',
      type: 'email',
      source: '$string',
    });
    expect(
      ruleFromForm({
        ...form,
        method: 'replace',
        type: 'pattern',
        pattern: 'a',
      }),
    ).toEqual({
      kind: 'editable',
      method: 'replace',
      type: 'pattern',
      source: '$string',
      pattern: 'a',
      // No group in the pattern: nothing to replace alone.
      replaceCaptured: false,
      placeholder: 'left over',
    });
  });

  it('keeps the id of a rule saved without a change, and only then', () => {
    const [stored] = readRules(
      config({
        rules: {
          z: {
            type: 'pattern',
            pattern: 'a(b)',
            replaceGroups: [1],
            redaction: { method: 'replace', text: 'Z' },
          },
        },
        applications: { $string: ['z'] },
      }),
    );
    const original = stored as EditableRule;
    const form = { ...original, source: ' $string ' };
    expect(ruleFromForm(form, original).ruleId).toBe('z');
    expect(
      ruleFromForm({ ...form, placeholder: 'Y' }, original).ruleId,
    ).toBeUndefined();
  });

  it('keeps the own text of a built-in when only where it applies changes', () => {
    const original = config({ applications: { $string: ['@email:replace'] } });
    const [stored] = readRules(original);
    const moved = ruleFromForm(
      { ...(stored as EditableRule), source: 'extra.mail' },
      stored as EditableRule,
    );
    expect(JSON.parse(writeRules([moved], original))).toEqual({
      rules: {
        0: { type: 'email', redaction: { method: 'replace', text: '[email]' } },
      },
      applications: { 'extra.mail': ['0'] },
    });
  });
});

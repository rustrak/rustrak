import type { UptimeMonitorResponse } from '@rustrak/client';
import { describe, expect, it } from 'vitest';
import type { Translate } from '@/shared/lib/error-copy';
import {
  DEFAULT_UPTIME_FORM,
  formFromMonitor,
  inputFromForm,
  uptimeFormSchema,
} from './uptime-form';

const t: Translate = (key) => key;
const schema = uptimeFormSchema(t);

const filled = {
  ...DEFAULT_UPTIME_FORM,
  name: 'API',
  url: 'https://example.com/health',
};

describe('uptimeFormSchema', () => {
  it("accepts Sentry's defaults with a name and a URL", () => {
    expect(schema.safeParse(filled).success).toBe(true);
    expect(DEFAULT_UPTIME_FORM).toMatchObject({
      method: 'GET',
      interval_seconds: 60,
      timeout_ms: 5000,
      downtime_threshold: 3,
      recovery_threshold: 1,
      trace_sampling: false,
    });
  });

  it('refuses a URL with no host and keeps private addresses', () => {
    const url = (u: string) => schema.safeParse({ ...filled, url: u }).success;
    expect(url('https://?')).toBe(false);
    expect(url('http://')).toBe(false);
    expect(url('https://user:secret@example.com/health')).toBe(false);
    expect(url('http://10.0.0.5:8080/health?x=1')).toBe(true);
    expect(url('http://localhost/health')).toBe(true);
  });

  it("explains every rule in the reader's language", () => {
    const parsed = schema.safeParse({
      ...filled,
      name: ' ',
      url: 'ftp://example.com',
      timeout_ms: 500,
      downtime_threshold: 0,
      recovery_threshold: Number.NaN,
      environment: '',
    });
    const messages = Object.fromEntries(
      (parsed.error?.issues ?? []).map((i) => [i.path[0], i.message]),
    );
    expect(messages).toEqual({
      name: 'validation.nameRequired',
      url: 'validation.urlInvalid',
      timeout_ms: 'validation.numberRange',
      downtime_threshold: 'validation.numberRange',
      recovery_threshold: 'validation.numberRange',
      environment: 'validation.environmentRequired',
    });
  });

  it('refuses an assertion that is not a JSON object', () => {
    const assertion = (a: string) =>
      schema.safeParse({ ...filled, assertion: a }).error?.issues[0]?.message;
    expect(assertion('{"root": ')).toBe('validation.assertionJson');
    expect(assertion('[]')).toBe('validation.assertionJson');
    expect(assertion('')).toBeUndefined();
    expect(
      assertion('{"root": {"op": "and", "children": []}}'),
    ).toBeUndefined();
  });

  it('refuses a header row without a name', () => {
    const parsed = schema.safeParse({
      ...filled,
      headers: [{ name: '', value: 'x' }],
    });
    expect(parsed.success).toBe(false);
  });
});

describe('inputFromForm', () => {
  // An empty body is sent as one: the server keeps a body left out.
  it('trims and drops empty header rows', () => {
    expect(
      inputFromForm({
        ...filled,
        name: ' API ',
        url: ' https://example.com/health ',
        headers: [
          { name: 'X-Probe', value: 'yes' },
          { name: ' ', value: '' },
        ],
        body: '',
      }),
    ).toEqual({
      name: 'API',
      environment: 'production',
      config: {
        url: 'https://example.com/health',
        method: 'GET',
        headers: [['X-Probe', 'yes']],
        body: '',
        interval_seconds: 60,
        timeout_ms: 5000,
        downtime_threshold: 3,
        recovery_threshold: 1,
        trace_sampling: false,
        assertion: null,
      },
    });
  });

  it("sends the assertion as Sentry's JSON, and none when left empty", () => {
    const assertion = {
      root: {
        op: 'status_code_check',
        value: 204,
        operator: { cmp: 'equals' },
      },
    } as const;
    expect(
      inputFromForm({ ...filled, assertion: JSON.stringify(assertion) }).config
        .assertion,
    ).toEqual(assertion);
    // Empty on an edit removes the stored one, back to checking for a 2xx.
    expect(
      inputFromForm({ ...filled, assertion: '  ' }).config.assertion,
    ).toBeNull();
  });
});

describe('formFromMonitor', () => {
  it('round-trips a saved monitor', () => {
    const monitor = {
      id: '00000000-0000-0000-0000-000000000001',
      name: 'API',
      environment: 'staging',
      status: 'active',
      uptime_status: 'ok',
      next_check_at: null,
      last_checked_at: null,
      created_at: '2026-01-01T00:00:00Z',
      config: {
        url: 'https://example.com',
        method: 'POST',
        headers: [['A', 'b']],
        body: 'ping',
        interval_seconds: 300,
        timeout_ms: 2000,
        downtime_threshold: 2,
        recovery_threshold: 2,
        trace_sampling: true,
        assertion: {
          root: {
            op: 'json_path',
            value: '$.status',
            operator: { cmp: 'equals' },
            operand: { jsonpath_op: 'literal', value: 'ok' },
          },
        },
      },
    } satisfies UptimeMonitorResponse;
    const form = formFromMonitor(monitor);
    expect(form.headers).toEqual([{ name: 'A', value: 'b' }]);
    // Indented, so it reads and edits as a tree.
    expect(form.assertion).toContain('\n  "root": {');
    expect(inputFromForm(form)).toEqual({
      name: 'API',
      environment: 'staging',
      config: monitor.config,
    });
  });
});

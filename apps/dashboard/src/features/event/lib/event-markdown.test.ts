import { describe, expect, it } from 'vitest';
import {
  breadcrumbsMarkdown,
  eventToMarkdown,
  stackTraceMarkdown,
} from './event-markdown';

const issue = {
  id: 'issue-uuid',
  short_id: 'API-42',
  title: "TypeError: Cannot read properties of undefined (reading 'name')",
  culprit: 'src/users.ts in getUser',
};

function event(data: Record<string, unknown>) {
  return {
    id: 'event-uuid',
    event_id: 'abc123',
    timestamp: '2026-12-01T10:00:00Z',
    release: 'api@1.4.0',
    environment: 'production',
    platform: 'node',
    sdk_name: 'sentry.javascript.node',
    sdk_version: '9.1.0',
    data,
  };
}

function render(data: Record<string, unknown>) {
  return eventToMarkdown({
    issue,
    event: event(data),
    projectId: 7,
    url: 'https://rustrak.example.com/projects/7/issues/issue-uuid/events/event-uuid',
  });
}

const frame = (n: number, extra: Record<string, unknown> = {}) => ({
  filename: `src/f${n}.ts`,
  function: `fn${n}`,
  lineno: n,
  in_app: true,
  ...extra,
});

describe('eventToMarkdown', () => {
  it('opens with the title and what identifies the event', () => {
    const md = render({});
    expect(md.startsWith(`# ${issue.title}\n`)).toBe(true);
    expect(md).toContain('API-42');
    expect(md).toContain('src/users.ts in getUser');
    expect(md).toContain('api@1.4.0');
    expect(md).toContain('production');
    expect(md).toContain('sentry.javascript.node 9.1.0');
  });

  it('writes the stack trace newest frame first, with the source line of in-app frames', () => {
    const md = render({
      exception: {
        values: [
          {
            type: 'TypeError',
            value: 'boom',
            stacktrace: {
              frames: [
                frame(1, { in_app: false, filename: 'node:internal' }),
                frame(2, {
                  pre_context: ['const user = find(id);'],
                  context_line: 'return user.name;',
                  post_context: ['}'],
                }),
              ],
            },
          },
        ],
      },
    });
    expect(md).toContain('TypeError: boom');
    const newest = md.indexOf('at fn2 (src/f2.ts:2)');
    const oldest = md.indexOf('at fn1 (node:internal:1)');
    expect(newest).toBeGreaterThan(-1);
    expect(oldest).toBeGreaterThan(newest);
    expect(md).toContain('> 2 | return user.name;');
    expect(md).toContain('  1 | const user = find(id);');
    // Library frames are named, never quoted.
    expect(md).not.toMatch(/\| .*node:internal/);
  });

  it('writes a chained exception outermost first', () => {
    const md = render({
      exception: {
        values: [
          { type: 'DbError', value: 'timeout' },
          { type: 'HttpError', value: 'failed' },
        ],
      },
    });
    expect(md.indexOf('HttpError: failed')).toBeLessThan(
      md.indexOf('DbError: timeout'),
    );
  });

  it('keeps only the 16 newest frames and says how many it left out', () => {
    const frames = Array.from({ length: 20 }, (_, i) => frame(i + 1));
    const md = render({
      exception: { values: [{ type: 'E', stacktrace: { frames } }] },
    });
    expect(md).toContain('at fn20 ');
    expect(md).toContain('at fn5 ');
    expect(md).not.toContain('at fn4 ');
    expect(md).toContain('4 older frames omitted');
  });

  it('uses the crashed thread when no exception carries a stack', () => {
    const md = render({
      exception: { values: [{ type: 'SIGSEGV', value: 'crash' }] },
      threads: {
        values: [
          { id: 1, name: 'worker', stacktrace: { frames: [frame(1)] } },
          {
            id: 2,
            name: 'main',
            crashed: true,
            stacktrace: { frames: [frame(9)] },
          },
        ],
      },
    });
    expect(md).toContain('Thread main');
    expect(md).toContain('at fn9 ');
    expect(md).not.toContain('at fn1 ');
  });

  it('writes a message event its message', () => {
    const md = render({ logentry: { formatted: 'Payment declined' } });
    expect(md).toContain('## Message\n\nPayment declined');
  });

  it('lists tags, the request and runtime contexts', () => {
    const md = render({
      tags: { browser: 'Chrome 120', handled: false },
      request: { method: 'POST', url: 'https://api.example.com/orders' },
      contexts: {
        runtime: { name: 'node', version: '22.1.0' },
        trace: { trace_id: 'x' },
      },
    });
    expect(md).toContain('- browser: Chrome 120');
    expect(md).toContain('- handled: false');
    expect(md).toContain('POST https://api.example.com/orders');
    expect(md).toContain('- runtime: node 22.1.0');
    expect(md).not.toContain('- trace:');
  });

  it('keeps the 10 newest breadcrumbs, each cut to a readable length', () => {
    const breadcrumbs = Array.from({ length: 12 }, (_, i) => ({
      category: 'http',
      message: `crumb ${i + 1}`,
    }));
    breadcrumbs.push({ category: 'log', message: 'x'.repeat(2000) });
    const md = render({ breadcrumbs: { values: breadcrumbs } });
    expect(md).not.toContain('crumb 3\n');
    expect(md).toContain('crumb 4');
    expect(md).toContain('crumb 12');
    expect(md).not.toContain('x'.repeat(501));
  });

  it('keeps each breadcrumb on its own line', () => {
    const md = render({
      breadcrumbs: [{ category: 'console', message: '\n--- step two ---' }],
    });
    expect(md).toContain('- console --- step two ---\n');
  });

  it('leaves out who the user is', () => {
    const md = render({
      user: { email: 'jane@example.com', ip_address: '1.2.3.4' },
    });
    expect(md).not.toContain('jane@example.com');
    expect(md).not.toContain('1.2.3.4');
  });

  it('ends with the link and how an agent with the MCP server reads the rest', () => {
    const md = render({});
    expect(md).toContain(
      'https://rustrak.example.com/projects/7/issues/issue-uuid/events/event-uuid',
    );
    expect(md).toContain(
      'get_event(project_id: 7, issue_id: "issue-uuid", event_id: "event-uuid")',
    );
  });
});

describe('section copies', () => {
  it('writes one stack trace as a fenced block', () => {
    const md = stackTraceMarkdown({
      values: [{ type: 'E', value: 'x', stacktrace: { frames: [frame(1)] } }],
    });
    expect(md).toBe('```\nE: x\n  at fn1 (src/f1.ts:1) [in app]\n```');
  });

  it("writes a thread's own stack when it has no exception", () => {
    const md = stackTraceMarkdown(undefined, {
      name: 'main',
      stacktrace: { frames: [frame(3)] },
    });
    expect(md).toContain('Thread main\n  at fn3 ');
  });

  it('copies every breadcrumb unless told to keep fewer', () => {
    const crumbs = Array.from({ length: 12 }, (_, i) => ({
      message: `crumb ${i + 1}`,
    }));
    expect(breadcrumbsMarkdown(crumbs).split('\n')).toHaveLength(12);
    expect(breadcrumbsMarkdown(crumbs, 2)).toBe('- crumb 11\n- crumb 12');
  });

  it('strips terminal colours', () => {
    const md = stackTraceMarkdown({
      values: [{ type: 'E', value: '\u001b[31mred\u001b[0m' }],
    });
    expect(md).toContain('E: red');
    expect(md).not.toContain('\u001b');
  });
});

describe('review fixes', () => {
  it('keeps a breadcrumb whose time is out of range, without the time', () => {
    const md = breadcrumbsMarkdown([{ timestamp: 9e12, message: 'late' }]);
    expect(md).toBe('- late');
  });

  it('keeps every breadcrumb when there are fewer than the limit', () => {
    const crumbs = Array.from({ length: 9 }, (_, i) => ({
      message: `crumb ${i + 1}`,
    }));
    expect(breadcrumbsMarkdown(crumbs, 10).split('\n')).toHaveLength(9);
  });

  it('leaves out the feedback context, which names the person', () => {
    const md = render({
      contexts: {
        feedback: { name: 'Jane Doe', contact_email: 'jane@example.com' },
        runtime: { name: 'node' },
      },
    });
    expect(md).not.toContain('Jane Doe');
    expect(md).toContain('- runtime: node');
  });

  it('reads the legacy message object', () => {
    const md = render({ message: { message: 'Line one\nline two' } });
    expect(md).toContain('## Message\n\nLine one\nline two');
  });

  it('fences the trace longer than any backtick run inside it', () => {
    const md = stackTraceMarkdown({
      values: [{ type: 'E', value: 'bad\n```\nmore' }],
    });
    expect(md.startsWith('````\n')).toBe(true);
    expect(md.endsWith('\n````')).toBe(true);
  });

  it('fences a trace with a huge number of backtick runs', () => {
    const value = '` '.repeat(200_000);
    const md = stackTraceMarkdown({ values: [{ type: 'E', value }] });
    expect(md.startsWith('```\n')).toBe(true);
  });
});

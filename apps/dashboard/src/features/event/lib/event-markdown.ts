import type { EventDetailResponse, IssueResponse } from '@rustrak/client';
import { readEventPayload } from '@/features/event/lib/event-payload';
import {
  type ExceptionChain,
  findBestThread,
  type StackFrame,
  type Thread,
} from '@/features/event/lib/format-stack-trace';
import { stripAnsi } from '@/shared/lib/ansi';

/**
 * Bounds that keep the copy small enough to paste into an LLM whole: the
 * frames nearest the error, the last few breadcrumbs, each cut short. The rest
 * stays one MCP call away, which the footer names.
 */
const MAX_FRAMES = 16;
const MAX_BREADCRUMBS = 10;
const MAX_BREADCRUMB_CHARS = 500;

type Payload = ReturnType<typeof readEventPayload>;
type Breadcrumb = Payload['breadcrumbs'][number];

/**
 * The event as Markdown, for a reader that is a language model: what broke,
 * where in the reader's own code, and what led up to it. Who the user was is
 * left out, since the copy is made to leave Rustrak.
 */
export function eventToMarkdown({
  issue,
  event,
  projectId,
  url,
}: {
  issue: Pick<IssueResponse, 'id' | 'short_id' | 'title' | 'culprit'>;
  event: Pick<
    EventDetailResponse,
    | 'id'
    | 'event_id'
    | 'timestamp'
    | 'release'
    | 'environment'
    | 'platform'
    | 'sdk_name'
    | 'sdk_version'
    | 'data'
  >;
  projectId: number;
  url: string;
}): string {
  const data = event.data as Record<string, unknown>;
  const payload = readEventPayload(data);
  const sections = [
    `# ${issue.title}`,
    facts([
      ['Issue', issue.short_id],
      ['Culprit', issue.culprit && `\`${issue.culprit}\``],
      ['Event', `${event.event_id} at ${event.timestamp}`],
      ['Release', event.release],
      ['Environment', event.environment],
      ['Platform', event.platform],
      ['SDK', [event.sdk_name, event.sdk_version].filter(Boolean).join(' ')],
    ]),
    messageSection(data),
    heading(
      'Stack trace',
      stackTraceMarkdown(payload.exception, findBestThread(payload.threads)),
    ),
    requestSection(data.request),
    listSection('Tags', Object.entries(payload.tags)),
    listSection('Contexts', runtimeContexts(payload.contexts)),
    heading(
      'Breadcrumbs (newest last)',
      breadcrumbsMarkdown(payload.breadcrumbs, MAX_BREADCRUMBS),
    ),
    [
      '---',
      `[${issue.short_id}](${url}) in Rustrak. With the Rustrak MCP server, ` +
        `\`get_event(project_id: ${projectId}, issue_id: "${issue.id}", event_id: "${event.id}")\`` +
        ' returns the whole event.',
    ].join('\n\n'),
  ];
  // SDK messages can carry terminal colours, which are noise outside one.
  return stripAnsi(`${sections.filter(Boolean).join('\n\n')}\n`);
}

function heading(title: string, body: string): string {
  return body ? `## ${title}\n\n${body}` : '';
}

function facts(rows: [string, string | null | undefined][]): string {
  return rows
    .filter(([, value]) => value)
    .map(([key, value]) => `- ${key}: ${value}`)
    .join('\n');
}

function listSection(title: string, rows: [string, string][]): string {
  if (rows.length === 0) return '';
  return `## ${title}\n\n${rows.map(([k, v]) => `- ${k}: ${v}`).join('\n')}`;
}

function messageSection(data: Record<string, unknown>): string {
  const logentry = asRecord(data.logentry);
  const message = asRecord(data.message);
  const text =
    str(logentry?.formatted) ??
    str(logentry?.message) ??
    str(data.message) ??
    str(message?.formatted) ??
    str(message?.message);
  return text ? `## Message\n\n${text}` : '';
}

/**
 * A stack trace as a fenced block, exceptions outermost first: the order a
 * stack trace prints in. A native crash may send its stack on the thread
 * rather than on the exception; then that thread's stack is the one written.
 */
export function stackTraceMarkdown(
  exception: ExceptionChain | undefined,
  thread?: Thread,
): string {
  const values = [...(exception?.values ?? [])].reverse();
  const blocks = values.map((value) =>
    [
      [value.type, value.value].filter(Boolean).join(': '),
      ...frameLines(value.stacktrace?.frames ?? []),
    ].join('\n'),
  );
  const anyStack = values.some((v) => v.stacktrace?.frames?.length);
  if (!anyStack && thread?.stacktrace?.frames?.length) {
    blocks.push(
      [
        `Thread ${thread.name ?? thread.id ?? ''}`.trim(),
        ...frameLines(thread.stacktrace.frames),
      ].join('\n'),
    );
  }
  if (blocks.length === 0) return '';
  const body = stripAnsi(blocks.join('\n\n'));
  // Longer than any run of backticks inside, so a message cannot close it.
  // A reduce, not a spread: one argument per run overflows the call stack.
  const longest = (body.match(/`+/g) ?? []).reduce(
    (max, run) => Math.max(max, run.length),
    0,
  );
  const fence = '`'.repeat(Math.max(3, longest + 1));
  return `${fence}\n${body}\n${fence}`;
}

/**
 * Newest frame first. The source around a frame is quoted only for the
 * reader's own code: a library's internals are named, not shown. An SDK that
 * marks nothing in-app gets every frame quoted rather than none.
 */
function frameLines(frames: StackFrame[]): string[] {
  const newest = [...frames].reverse();
  const shown = newest.slice(0, MAX_FRAMES);
  const anyInApp = frames.some((f) => f.in_app);
  const lines = shown.flatMap((frame) => {
    const where = [
      frame.filename ?? frame.module ?? frame.package ?? '?',
      frame.lineno,
      frame.colno,
    ]
      .filter((part) => part != null)
      .join(':');
    const head = `  at ${frame.function ?? '?'} (${where})${frame.in_app ? ' [in app]' : ''}`;
    const quote = anyInApp ? frame.in_app : frame.in_app !== false;
    return quote ? [head, ...sourceLines(frame)] : [head];
  });
  const omitted = newest.length - shown.length;
  if (omitted > 0) lines.push(`  … ${omitted} older frames omitted`);
  return lines;
}

function sourceLines(frame: StackFrame): string[] {
  if (frame.context_line == null || frame.lineno == null) return [];
  const pre = frame.pre_context ?? [];
  const post = frame.post_context ?? [];
  const first = frame.lineno - pre.length;
  const lines = [...pre, frame.context_line, ...post];
  const width = String(first + lines.length - 1).length;
  return lines.map((line, i) => {
    const n = first + i;
    const mark = n === frame.lineno ? '>' : ' ';
    return `      ${mark} ${String(n).padStart(width)} | ${line}`;
  });
}

function requestSection(request: unknown): string {
  const r = asRecord(request);
  const line = [str(r?.method), str(r?.url)].filter(Boolean).join(' ');
  return line ? `## Request\n\n${line}` : '';
}

/**
 * Only the contexts that describe where the code ran. Others can name a
 * person: `feedback` carries the name of whoever sent it.
 */
const RUNTIME_CONTEXTS = new Set(['runtime', 'os', 'browser', 'device', 'app']);

/** The runtime, OS, browser, device and app the event came from. */
function runtimeContexts(contexts: Payload['contexts']): [string, string][] {
  return Object.entries(contexts ?? {}).flatMap(([key, context]) => {
    if (!RUNTIME_CONTEXTS.has(key)) return [];
    const value = [str(context.name), str(context.version)]
      .filter(Boolean)
      .join(' ');
    return value ? [[key, value] as [string, string]] : [];
  });
}

/** Breadcrumbs as a list, oldest first, keeping the `max` newest. */
export function breadcrumbsMarkdown(
  crumbs: Breadcrumb[],
  max = crumbs.length,
): string {
  const lines = crumbs.slice(Math.max(0, crumbs.length - max)).map((crumb) => {
    // A finite number can still be past the range of a Date.
    const date = new Date((crumb.timestamp ?? Number.NaN) * 1000);
    const time = Number.isNaN(date.getTime())
      ? ''
      : `[${date.toISOString().slice(11, 19)}] `;
    const text = [
      crumb.category ?? crumb.type,
      crumb.level && crumb.level !== 'info' ? `(${crumb.level})` : null,
      crumb.message,
      crumb.data ? JSON.stringify(crumb.data) : null,
    ]
      .filter(Boolean)
      .join(' ')
      // A newline in a console message would end the list item early.
      .replace(/\s+/g, ' ')
      .trim();
    return `- ${time}${cut(text, MAX_BREADCRUMB_CHARS)}`;
  });
  return stripAnsi(lines.join('\n'));
}

function cut(text: string, max: number): string {
  return text.length > max ? `${text.slice(0, max - 1)}…` : text;
}

function str(value: unknown): string | undefined {
  return typeof value === 'string' && value !== '' ? value : undefined;
}

function asRecord(value: unknown): Record<string, unknown> | undefined {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined;
}

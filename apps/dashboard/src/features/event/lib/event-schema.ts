import { z } from 'zod';
import { parseEpochSeconds } from '@/shared/lib/protocol-timestamp';

/**
 * An optional field that also accepts `null`, read as absent the way Relay
 * reads it. sentry-ruby writes the key with `null` instead of leaving it out:
 * `name` and `stacktrace` on its thread, `level` and `type` on a breadcrumb.
 */
function absent<T extends z.ZodType>(schema: T) {
  return z.preprocess(
    (value) => (value === null ? undefined : value),
    schema.optional(),
  );
}

/**
 * Source lines around a frame. sentry-ruby pads the window with `null` where
 * it runs past either end of the file, and one `null` made the whole
 * `exception` parse fail. Those entries are dropped.
 */
const contextLines = absent(
  z
    .array(z.string().nullable())
    .transform((lines) => lines.filter((line) => line !== null)),
);

/**
 * Schema for a stack frame in an exception.
 */
const stackFrameSchema = z.object({
  filename: absent(z.string()),
  function: absent(z.string()),
  module: absent(z.string()),
  package: absent(z.string()),
  raw_function: absent(z.string()),
  lineno: absent(z.number()),
  colno: absent(z.number()),
  in_app: absent(z.boolean()),
  context_line: absent(z.string()),
  pre_context: contextLines,
  post_context: contextLines,
  vars: absent(z.record(z.string(), z.unknown())),
});

/** Schema for a stack trace, shared by exceptions and threads. */
const stacktraceSchema = absent(
  z.object({
    frames: absent(z.array(stackFrameSchema)),
  }),
);

/**
 * Schema for an exception value.
 */
const exceptionValueSchema = z.object({
  type: absent(z.string()),
  value: absent(z.string()),
  /** Cross-references a `Thread.id` — links this exception to the thread that raised it. */
  thread_id: absent(z.union([z.string(), z.number()])),
  stacktrace: stacktraceSchema,
});

/**
 * Schema for the exception object in a Sentry event.
 */
const exceptionSchema = z
  .object({
    values: absent(z.array(exceptionValueSchema)),
  })
  .optional();

/**
 * Schema for a single thread entry (native crashes, Go panics, JVM thread
 * dumps — stack traces that arrive outside the `exception` object).
 */
const threadSchema = z.object({
  id: absent(z.union([z.string(), z.number()])),
  name: absent(z.string()),
  crashed: absent(z.boolean()),
  current: absent(z.boolean()),
  main: absent(z.boolean()),
  state: absent(z.string()),
  stacktrace: stacktraceSchema,
});

/**
 * Schema for `threads` (can be array or object with values, same shape as breadcrumbs).
 */
const threadsSchema = z.union([
  z.array(threadSchema),
  z.object({ values: z.array(threadSchema).optional() }),
]);

/**
 * Schema for a breadcrumb entry.
 *
 * `timestamp` is deliberately left open here and read by `parseEpochSeconds`
 * in {@link normalizeBreadcrumbs}. The protocol allows epoch seconds or an
 * RFC 3339 string, and which one arrives depends on the SDK (`sentry-python`
 * sends the string). A `z.number()` here made one string crumb fail the whole
 * `breadcrumbs` parse, and the section vanished from the page for every event
 * those SDKs sent. Relay reads a timestamp it cannot parse as absent and keeps
 * the crumb, so an unreadable value is `undefined` rather than a reason to
 * drop anything.
 */
const breadcrumbSchema = z.object({
  timestamp: z.unknown().optional(),
  type: absent(z.string()),
  category: absent(z.string()),
  message: absent(z.string()),
  level: absent(z.string()),
  data: absent(z.record(z.string(), z.unknown())),
});

/**
 * Schema for breadcrumbs (can be array or object with values).
 */
const breadcrumbsSchema = z.union([
  z.array(breadcrumbSchema),
  z.object({ values: z.array(breadcrumbSchema).optional() }),
]);

/**
 * Schema for user information: the known fields plus `data` and any custom
 * key an SDK sent, which the User card lists as `data.<key>` (#745).
 */
const userSchema = z.record(z.string(), z.unknown()).optional();

/**
 * Schema for tags. Sentry SDKs can send tag values as string, boolean, or number.
 * A `null` is a value data scrubbing took out: it reads as an empty one,
 * and one `null` no longer hides every tag.
 */
const tagsSchema = z
  .record(z.string(), z.union([z.string(), z.boolean(), z.number(), z.null()]))
  .optional();

/**
 * Schema for contexts.
 */
const contextsSchema = z
  .record(z.string(), z.record(z.string(), z.unknown()))
  .optional();

/**
 * Schema for `modules` — a flat package-name → version map SDKs attach to
 * report the dependency versions running when the event was captured.
 */
const modulesSchema = z.record(z.string(), z.string()).optional();

/**
 * Parsed and validated event data types.
 */
type ValidatedEventBreadcrumbs = z.infer<typeof breadcrumbsSchema>;
type ValidatedEventThreads = z.infer<typeof threadsSchema>;

/**
 * Parse and validate event data from the Sentry event JSON.
 * Returns validated and type-safe data structures.
 */
export function parseEventData(eventData: Record<string, unknown>) {
  const exception = exceptionSchema.safeParse(eventData.exception);
  const breadcrumbs = breadcrumbsSchema.safeParse(eventData.breadcrumbs);
  const threads = threadsSchema.safeParse(eventData.threads);
  const contexts = contextsSchema.safeParse(eventData.contexts);
  const modules = modulesSchema.safeParse(eventData.modules);
  const tagsResult = tagsSchema.safeParse(eventData.tags);
  const user = userSchema.safeParse(eventData.user);

  const tags =
    tagsResult.success && tagsResult.data
      ? (Object.fromEntries(
          Object.entries(tagsResult.data).map(([k, v]) => [k, String(v ?? '')]),
        ) as Record<string, string>)
      : undefined;

  return {
    exception: exception.success ? exception.data : undefined,
    breadcrumbs: breadcrumbs.success ? breadcrumbs.data : undefined,
    threads: threads.success ? threads.data : undefined,
    contexts: contexts.success ? contexts.data : undefined,
    modules: modules.success ? modules.data : undefined,
    tags,
    user: user.success ? user.data : undefined,
  };
}

/**
 * Normalize breadcrumbs to always be an array, with every timestamp read
 * into epoch seconds the way Relay would have re-emitted it.
 */
export function normalizeBreadcrumbs(
  breadcrumbs: ValidatedEventBreadcrumbs | undefined,
): Array<{
  timestamp?: number;
  type?: string;
  category?: string;
  message?: string;
  level?: string;
  data?: Record<string, unknown>;
}> {
  if (!breadcrumbs) return [];
  const items = Array.isArray(breadcrumbs)
    ? breadcrumbs
    : (breadcrumbs.values ?? []);
  return items.map((crumb) => ({
    ...crumb,
    timestamp: parseEpochSeconds(crumb.timestamp),
  }));
}

/**
 * Normalize threads to always be an array.
 */
export function normalizeThreads(
  threads: ValidatedEventThreads | undefined,
): z.infer<typeof threadSchema>[] {
  if (!threads) return [];
  if (Array.isArray(threads)) return threads;
  return threads.values ?? [];
}

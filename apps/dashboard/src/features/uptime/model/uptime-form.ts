import type {
  Assertion,
  CreateUptimeMonitor,
  UptimeConfigInput,
  UptimeMethod,
  UptimeMonitorResponse,
} from '@rustrak/client';
import { z } from 'zod';
import type { Translate } from '@/shared/lib/error-copy';

/** Server limits (apps/server/src/models/uptime.rs), Sentry's own. */
export const INTERVALS = [60, 300, 600, 1200, 1800, 3600] as const;
export const METHODS = [
  'GET',
  'POST',
  'HEAD',
  'PUT',
  'DELETE',
  'PATCH',
  'OPTIONS',
] as const satisfies readonly UptimeMethod[];
const MAX_THRESHOLD = 720;

/** What the uptime form collects. */
export function uptimeFormSchema(t: Translate) {
  // A cleared number input is NaN; it gets the same message as one out of range.
  const count = (min: number, max: number) => {
    const error = t('validation.numberRange', { min, max });
    return z
      .number({ error })
      .int({ error })
      .min(min, { error })
      .max(max, { error });
  };
  return z.object({
    name: z
      .string()
      .trim()
      .min(1, t('validation.nameRequired'))
      .max(128, t('validation.tooLong', { max: 128 })),
    url: z
      .string()
      .trim()
      .max(255, t('validation.tooLong', { max: 255 }))
      .refine(isHttpUrl, t('validation.urlInvalid')),
    method: z.enum(METHODS),
    interval_seconds: z.union(INTERVALS.map((i) => z.literal(i))),
    timeout_ms: count(1000, 60_000),
    // On the list, so the message shows under the rows. A row left wholly
    // empty is dropped on save.
    headers: z
      .array(z.object({ name: z.string(), value: z.string() }))
      .refine(
        (rows) => rows.every((h) => h.name.trim() !== '' || h.value === ''),
        { error: t('validation.headerName') },
      ),
    body: z.string(),
    environment: z
      .string()
      .trim()
      .min(1, t('validation.environmentRequired'))
      .max(64, t('validation.tooLong', { max: 64 })),
    downtime_threshold: count(1, MAX_THRESHOLD),
    recovery_threshold: count(1, MAX_THRESHOLD),
    trace_sampling: z.boolean(),
    // Sentry's assertion as JSON; the server checks the tree and names the
    // node it refuses. Empty checks for a 2xx.
    assertion: z
      .string()
      .refine((a) => a.trim() === '' || parseObject(a) !== undefined, {
        error: t('validation.assertionJson'),
      }),
  });
}

export type UptimeFormData = z.infer<ReturnType<typeof uptimeFormSchema>>;

/** Sentry's defaults: every minute, 5 s timeout, down after three failures. */
export const DEFAULT_UPTIME_FORM: UptimeFormData = {
  name: '',
  url: '',
  method: 'GET',
  interval_seconds: 60,
  timeout_ms: 5000,
  headers: [],
  body: '',
  environment: 'production',
  downtime_threshold: 3,
  recovery_threshold: 1,
  trace_sampling: false,
  assertion: '',
};

export function formFromMonitor(
  monitor: UptimeMonitorResponse,
): UptimeFormData {
  const { config } = monitor;
  return {
    ...config,
    interval_seconds:
      config.interval_seconds as UptimeFormData['interval_seconds'],
    headers: config.headers.map(([name, value]) => ({ name, value })),
    body: config.body ?? '',
    assertion: config.assertion
      ? JSON.stringify(config.assertion, null, 2)
      : '',
    name: monitor.name,
    environment: monitor.environment,
  };
}

/**
 * The create body; an edit sends the same fields. The body goes as typed,
 * empty included: the server keeps one that is left out.
 */
export function inputFromForm(
  data: UptimeFormData,
): CreateUptimeMonitor & { config: UptimeConfigInput } {
  return {
    name: data.name.trim(),
    environment: data.environment.trim(),
    config: {
      url: data.url.trim(),
      method: data.method,
      headers: data.headers
        .filter((h) => h.name.trim() !== '')
        .map((h): [string, string] => [h.name.trim(), h.value]),
      body: data.body,
      interval_seconds: data.interval_seconds,
      timeout_ms: data.timeout_ms,
      downtime_threshold: data.downtime_threshold,
      recovery_threshold: data.recovery_threshold,
      trace_sampling: data.trace_sampling,
      // Sent empty as null: the server keeps an assertion left out.
      assertion: (parseObject(data.assertion) as Assertion | undefined) ?? null,
    },
  };
}

/** A JSON object, or `undefined` for anything else. */
function parseObject(text: string): object | undefined {
  try {
    const value: unknown = JSON.parse(text);
    return value && typeof value === 'object' && !Array.isArray(value)
      ? value
      : undefined;
  } catch {
    return undefined;
  }
}

/** An absolute http(s) URL with a host, as the server will request it. */
function isHttpUrl(value: string): boolean {
  if (!URL.canParse(value)) return false;
  const { protocol, hostname, username, password } = new URL(value);
  // Credentials go in a header, which is masked; the URL is not.
  return (
    (protocol === 'http:' || protocol === 'https:') &&
    hostname !== '' &&
    username === '' &&
    password === ''
  );
}

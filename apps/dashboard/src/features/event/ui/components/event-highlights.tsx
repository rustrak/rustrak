import type { EventDetailResponse } from '@rustrak/client';
import { useTranslations } from '@/shared/i18n/use-translations';
import { type MetaNode, metaTreeAt, nodeOf } from '@/shared/lib/meta';
import { cn } from '@/shared/lib/utils';
import { AnnotatedText } from '@/shared/ui/components/annotated-text';

interface EventHighlightsProps {
  event: EventDetailResponse;
  tags: Record<string, string>;
  contexts?: Record<string, Record<string, unknown>>;
  eventData: Record<string, unknown>;
}

function asRecord(v: unknown): Record<string, unknown> | undefined {
  return v && typeof v === 'object'
    ? (v as Record<string, unknown>)
    : undefined;
}

function str(v: unknown): string | undefined {
  if (v === null || v === undefined) return undefined;
  if (typeof v === 'boolean') return v ? 'yes' : 'no';
  const s = String(v);
  return s.length > 0 ? s : undefined;
}

interface Highlight {
  labelKey: string;
  value?: string;
  mono?: boolean;
  /** What data scrubbing recorded for the value, when it is the event's own. */
  meta?: MetaNode;
}

/**
 * Read-only "Highlights" panel: the handful of promoted attributes Sentry shows
 * at a glance, synthesized from the event's fields, tags and contexts.
 */
export function EventHighlights({
  event,
  tags,
  contexts,
  eventData,
}: EventHighlightsProps) {
  const t = useTranslations('events');
  const firstException = asRecord(
    (asRecord(eventData.exception)?.values as unknown[] | undefined)?.[0],
  );
  const mechanism = asRecord(firstException?.mechanism);
  const request = asRecord(eventData.request);
  const runtime = asRecord(contexts?.runtime);
  const trace = asRecord(contexts?.trace);
  // The event's own value, with what scrubbing recorded for it; else the
  // tag's, which has no annotation of the field's; else, when scrubbing
  // took the value out, that.
  const own = (value: unknown, path: string[], tag?: string) => {
    const meta = nodeOf(metaTreeAt(eventData._meta, path));
    const text = str(value);
    if (text !== undefined) return { value: text, meta };
    if (tag) return { value: tag };
    return { value: undefined, meta };
  };

  const runtimeLabel =
    [str(runtime?.name), str(runtime?.version)].filter(Boolean).join(' ') ||
    tags['runtime.name'];

  const items: Highlight[] = [
    {
      labelKey: 'highlights.handled',
      value: tags.handled ?? str(mechanism?.handled),
    },
    { labelKey: 'highlights.level', value: event.level ?? tags.level },
    {
      labelKey: 'highlights.transaction',
      ...own(eventData.transaction, ['transaction'], tags.transaction),
      mono: true,
    },
    {
      labelKey: 'highlights.url',
      ...own(request?.url, ['request', 'url'], tags.url),
      mono: true,
    },
    {
      labelKey: 'highlights.environment',
      value: event.environment ?? tags.environment,
    },
    { labelKey: 'highlights.release', value: event.release, mono: true },
    // A release's build per target (Android versionCode, Apple build number).
    {
      labelKey: 'highlights.dist',
      ...own(eventData.dist, ['dist']),
      mono: true,
    },
    { labelKey: 'highlights.runtime', value: runtimeLabel || undefined },
    {
      labelKey: 'highlights.traceId',
      ...own(trace?.trace_id, ['contexts', 'trace', 'trace_id']),
      mono: true,
    },
    // A value scrubbing took out stays, to read `<redacted>`.
  ].filter((i: Highlight) => Boolean(i.value) || Boolean(i.meta?.rem?.length));

  if (items.length === 0) {
    return null;
  }

  const mid = Math.ceil(items.length / 2);
  const columns = [items.slice(0, mid), items.slice(mid)];

  return (
    <div className="grid grid-cols-1 md:grid-cols-2 gap-x-8">
      {columns.map((col, idx) => (
        <dl key={idx === 0 ? 'left' : 'right'} className="text-sm">
          {col.map((it) => (
            <div
              key={it.labelKey}
              className="flex items-center gap-4 rounded px-2 py-1.5 odd:bg-surface-hover/40"
            >
              <dt className="w-28 shrink-0 text-fg-subtle">{t(it.labelKey)}</dt>
              <dd
                className={cn(
                  'min-w-0 truncate',
                  it.mono && 'font-mono text-xs',
                )}
              >
                <AnnotatedText text={it.value} meta={it.meta} />
              </dd>
            </div>
          ))}
        </dl>
      ))}
    </div>
  );
}

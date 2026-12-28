import type { EventDetailResponse } from '@rustrak/client';
import { Button, CopyIcon, SelectedIcon } from '@rustrak/ui';
import { useFormatter } from 'use-intl';
import {
  isNonEmpty,
  keyValueRows,
  requestScrubbed,
} from '@/features/event/lib/event-payload';
import { useTranslations } from '@/shared/i18n/use-translations';
import { stripAnsi } from '@/shared/lib/ansi';
import {
  type MetaTree,
  metaTreeAt,
  nodeOf,
  scrubbedIn,
} from '@/shared/lib/meta';
import { cn } from '@/shared/lib/utils';
import { annotatedScalar } from '@/shared/ui/components/annotated-scalar';
import { AnnotatedText } from '@/shared/ui/components/annotated-text';
import { DataTree } from '@/shared/ui/components/data-tree';
import { useCopy } from '@/shared/ui/hooks/use-copy';

interface EventDetailsProps {
  event: EventDetailResponse;
}

interface DetailRowProps {
  label: string;
  /** An object or array is shown as a tree. */
  value: unknown;
  mono?: boolean;
  copyable?: boolean;
  /** What data scrubbing changed in the value and in it, from `_meta`. */
  meta?: MetaTree;
  /** Run on the text shown, after the ranges of `meta` cut it. */
  clean?: (text: string) => string;
  /** A name/value row: a value sent empty is still a value. */
  keepEmpty?: boolean;
}

function DetailRow({
  label,
  value,
  mono = false,
  copyable = false,
  meta,
  clean,
  keepEmpty = false,
}: DetailRowProps) {
  const t = useTranslations('events');
  const common = useTranslations('common');
  const { copied, copy } = useCopy(t('clipboardValueHint'));

  const own = nodeOf(meta);
  const scrubbed = Boolean(own?.rem?.length);
  const empty = value === '' && !keepEmpty;
  if ((value === null || value === undefined || empty) && !scrubbed) {
    return null;
  }
  if (value !== null && typeof value === 'object') {
    return (
      <div className="flex items-start gap-4 border-border-divider border-b py-2 last:border-b-0">
        <span className="w-1/4 shrink-0 text-body text-fg-muted">{label}</span>
        <DataTree
          value={value}
          scalar={annotatedScalar(meta)}
          className="min-w-0 flex-1"
        />
      </div>
    );
  }

  const displayValue =
    typeof value === 'boolean'
      ? value
        ? t('details.yes')
        : t('details.no')
      : String(value);

  return (
    <div className="flex items-start gap-4 border-border-divider border-b py-2 last:border-b-0">
      <span className="w-1/4 shrink-0 text-body text-fg-muted">{label}</span>
      <div className="flex min-w-0 flex-1 items-center gap-2">
        <span
          className={cn(
            'break-all text-fg-secondary',
            mono ? 'font-mono text-mono-sm' : 'text-body',
          )}
        >
          <AnnotatedText
            text={value == null ? null : displayValue}
            meta={own}
            clean={clean}
          />
        </span>
        {copyable && (
          <Button
            variant="ghost"
            size="xs"
            icon={copied ? SelectedIcon : CopyIcon}
            aria-label={common('copyLabel', { label })}
            onClick={() => copy(displayValue)}
          />
        )}
      </div>
    </div>
  );
}

interface SectionProps {
  title: string;
  children: React.ReactNode;
}

function Section({ title, children }: SectionProps) {
  return (
    <div className="space-y-2">
      <h4 className="text-column text-fg-meta">{title}</h4>
      <div className="rounded-xl border border-border-subtle bg-panel p-4">
        {children}
      </div>
    </div>
  );
}

/** The parts of a Sentry event payload these sections read. */
interface EventPayload {
  logentry?: { message?: string; formatted?: string; params?: unknown };
  request?: {
    method?: string;
    url?: string;
    headers?: unknown;
    env?: unknown;
    query_string?: unknown;
    fragment?: string;
    data?: unknown;
    inferred_content_type?: string;
    cookies?: unknown;
  };
  extra?: Record<string, unknown>;
  transaction?: string;
  exception?: {
    values?: Array<{ mechanism?: { type?: string; handled?: boolean } }>;
  };
}

export function EventDetails({ event }: EventDetailsProps) {
  const payload = event.data as EventPayload;

  return (
    <div className="space-y-6">
      <KeyInformation event={event} payload={payload} />
      <LogEntry
        logentry={payload.logentry}
        meta={metaTreeAt(event.data._meta, ['logentry'])}
      />
      <Deployment event={event} />
      <Sdk event={event} />
      <RequestInfo request={payload.request} data={event.data} />
      <ExtraData extra={payload.extra} data={event.data} />
    </div>
  );
}

function KeyInformation({
  event,
  payload,
}: {
  event: EventDetailResponse;
  payload: EventPayload;
}) {
  const format = useFormatter();
  const t = useTranslations('events');
  const mechanism = payload.exception?.values?.[0]?.mechanism;

  return (
    <Section title={t('details.keyInformation')}>
      <DetailRow
        label={t('details.eventId')}
        value={event.event_id}
        mono
        copyable
      />
      <DetailRow
        label={t('details.issueId')}
        value={event.issue_id}
        mono
        copyable
      />
      <DetailRow label={t('details.transaction')} value={payload.transaction} />
      <DetailRow
        label={t('details.timestamp')}
        value={format.dateTime(new Date(event.timestamp), 'precise')}
      />
      <DetailRow
        label={t('details.ingestedAt')}
        value={format.dateTime(new Date(event.ingested_at), 'precise')}
      />
      <DetailRow label={t('details.level')} value={event.level} />
      <DetailRow label={t('details.handled')} value={mechanism?.handled} />
      <DetailRow label={t('details.mechanism')} value={mechanism?.type} />
    </Section>
  );
}

function LogEntry({
  logentry,
  meta,
}: {
  logentry: EventPayload['logentry'];
  meta: MetaTree | undefined;
}) {
  const t = useTranslations('events');
  if (!logentry?.message && !logentry?.formatted && !scrubbedIn(meta)) {
    return null;
  }

  return (
    <Section title={t('details.logEntry')}>
      <DetailRow
        label={t('details.message')}
        value={logentry?.message}
        meta={metaTreeAt(meta, ['message'])}
        clean={stripAnsi}
      />
      <DetailRow
        label={t('details.formatted')}
        value={logentry?.formatted}
        meta={metaTreeAt(meta, ['formatted'])}
        clean={stripAnsi}
      />
      <DetailRow
        label={t('details.params')}
        value={logentry?.params}
        meta={metaTreeAt(meta, ['params'])}
      />
    </Section>
  );
}

function Deployment({ event }: { event: EventDetailResponse }) {
  const t = useTranslations('events');
  return (
    <Section title={t('details.deployment')}>
      <DetailRow label={t('details.platform')} value={event.platform} />
      <DetailRow label={t('details.environment')} value={event.environment} />
      <DetailRow label={t('details.release')} value={event.release} mono />
      <DetailRow label={t('details.serverName')} value={event.server_name} />
    </Section>
  );
}

function Sdk({ event }: { event: EventDetailResponse }) {
  const t = useTranslations('events');
  if (!event.sdk_name && !event.sdk_version) return null;

  return (
    <Section title={t('details.sdk')}>
      <DetailRow label={t('details.name')} value={event.sdk_name} />
      <DetailRow label={t('details.version')} value={event.sdk_version} mono />
    </Section>
  );
}

function RequestInfo({
  request,
  data,
}: {
  request: EventPayload['request'];
  data: Record<string, unknown>;
}) {
  const t = useTranslations('events');
  const meta = metaTreeAt(data._meta, ['request']);
  if (
    !request?.method &&
    !request?.url &&
    request?.data == null &&
    request?.cookies == null &&
    request?.query_string == null &&
    request?.fragment == null &&
    !requestScrubbed(meta)
  ) {
    return null;
  }

  return (
    <Section title={t('details.request')}>
      <DetailRow
        label={t('details.method')}
        value={request?.method}
        meta={metaTreeAt(meta, ['method'])}
      />
      <DetailRow
        label={t('details.url')}
        value={request?.url}
        mono
        meta={metaTreeAt(meta, ['url'])}
      />
      <RequestBody
        value={request?.data}
        contentType={request?.inferred_content_type}
        meta={metaTreeAt(meta, ['data'])}
      />
      <RequestPairs
        title={t('details.queryString')}
        values={request?.query_string}
        meta={metaTreeAt(meta, ['query_string'])}
      />
      <DetailRow
        label={t('details.fragment')}
        value={request?.fragment}
        mono
        meta={metaTreeAt(meta, ['fragment'])}
      />
      <RequestPairs
        title={t('details.cookies')}
        values={request?.cookies}
        meta={metaTreeAt(meta, ['cookies'])}
      />
      <KeyValueGroup
        title={t('details.headers')}
        values={request?.headers}
        meta={metaTreeAt(data._meta, ['request', 'headers'])}
      />
      <KeyValueGroup
        title={t('details.environment')}
        values={request?.env}
        meta={metaTreeAt(data._meta, ['request', 'env'])}
      />
    </Section>
  );
}

/** Form bodies Sentry lists as name/value rows; any other is a tree. */
const FORM_TYPES = new Set([
  'application/x-www-form-urlencoded',
  'multipart/form-data',
]);

/**
 * The request's body, as Sentry shows it: a form as name/value rows, JSON
 * or anything else as a tree, or the text the SDK sent.
 */
function RequestBody({
  value,
  contentType,
  meta,
}: {
  value: unknown;
  contentType: string | undefined;
  meta: MetaTree | undefined;
}) {
  const t = useTranslations('events');
  if (contentType && FORM_TYPES.has(contentType)) {
    return (
      <RequestPairs title={t('details.body')} values={value} meta={meta} />
    );
  }
  return <DetailRow label={t('details.body')} value={value} mono meta={meta} />;
}

/**
 * Name/value rows of an object or pairs; anything else, text an SDK sent
 * or a value scrubbing took out whole, as one row.
 */
function RequestPairs({
  title,
  values,
  meta,
}: {
  title: string;
  values: unknown;
  meta: MetaTree | undefined;
}) {
  if (values !== null && typeof values === 'object') {
    return <KeyValueGroup title={title} values={values} meta={meta} />;
  }
  return <DetailRow label={title} value={values} mono meta={meta} />;
}

/** A titled run of name/value rows inside a section, when there are any. */
function KeyValueGroup({
  title,
  values,
  meta,
}: {
  title: string;
  /** An object, or `[name, value]` pairs as Relay stores headers. */
  values: unknown;
  meta: MetaTree | undefined;
}) {
  const rows = keyValueRows(values);
  if (rows.length === 0) return null;

  return (
    <div className="mt-4">
      <p className="mb-2 text-column text-fg-meta">{title}</p>
      {rows.map(({ key, value, at }) => (
        <DetailRow
          key={at.join('.')}
          label={key}
          value={value}
          mono
          keepEmpty
          meta={metaTreeAt(meta, at)}
        />
      ))}
    </div>
  );
}

function ExtraData({
  extra,
  data,
}: {
  extra: EventPayload['extra'];
  data: Record<string, unknown>;
}) {
  const t = useTranslations('events');
  if (!isNonEmpty(extra)) return null;

  return (
    <Section title={t('details.extraData')}>
      {Object.entries(extra).map(([key, value]) => {
        const meta = metaTreeAt(data._meta, ['extra', key]);
        return (
          <DetailRow
            key={key}
            label={key}
            // An explicit null is a value the SDK sent, not a missing field,
            // unless scrubbing took it out.
            value={
              value === null
                ? nodeOf(meta)?.rem?.length
                  ? null
                  : 'null'
                : typeof value === 'object'
                  ? value
                  : String(value)
            }
            meta={meta}
          />
        );
      })}
    </Section>
  );
}

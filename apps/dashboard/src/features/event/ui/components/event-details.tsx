import type { EventDetailResponse } from '@rustrak/client';
import { Button, CopyIcon, SelectedIcon } from '@rustrak/ui';
import { useFormatter } from 'use-intl';
import { isNonEmpty } from '@/features/event/lib/event-payload';
import { useTranslations } from '@/shared/i18n/use-translations';
import { stripAnsi } from '@/shared/lib/ansi';
import { cn } from '@/shared/lib/utils';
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
}

function DetailRow({
  label,
  value,
  mono = false,
  copyable = false,
}: DetailRowProps) {
  const t = useTranslations('events');
  const common = useTranslations('common');
  const { copied, copy } = useCopy(t('clipboardValueHint'));

  if (value === null || value === undefined || value === '') return null;
  if (typeof value === 'object') {
    return (
      <div className="flex items-start gap-4 border-border-divider border-b py-2 last:border-b-0">
        <span className="w-1/4 shrink-0 text-body text-fg-muted">{label}</span>
        <DataTree value={value} className="min-w-0 flex-1" />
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
          {displayValue}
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
    headers?: Record<string, string>;
    env?: Record<string, string>;
    query_string?: string;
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
      <LogEntry logentry={payload.logentry} />
      <Deployment event={event} />
      <Sdk event={event} />
      <RequestInfo request={payload.request} />
      <ExtraData extra={payload.extra} />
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

function LogEntry({ logentry }: { logentry: EventPayload['logentry'] }) {
  const t = useTranslations('events');
  if (!logentry?.message && !logentry?.formatted) return null;

  return (
    <Section title={t('details.logEntry')}>
      <DetailRow
        label={t('details.message')}
        value={logentry.message && stripAnsi(logentry.message)}
      />
      <DetailRow
        label={t('details.formatted')}
        value={logentry.formatted && stripAnsi(logentry.formatted)}
      />
      <DetailRow label={t('details.params')} value={logentry.params} />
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

function RequestInfo({ request }: { request: EventPayload['request'] }) {
  const t = useTranslations('events');
  if (!request?.method && !request?.url) return null;

  return (
    <Section title={t('details.request')}>
      <DetailRow label={t('details.method')} value={request.method} />
      <DetailRow label={t('details.url')} value={request.url} mono />
      <DetailRow
        label={t('details.queryString')}
        value={request.query_string}
        mono
      />
      <KeyValueGroup title={t('details.headers')} values={request.headers} />
      <KeyValueGroup title={t('details.environment')} values={request.env} />
    </Section>
  );
}

/** A titled run of name/value rows inside a section, when there are any. */
function KeyValueGroup({
  title,
  values,
}: {
  title: string;
  values: Record<string, string> | undefined;
}) {
  if (!isNonEmpty(values)) return null;

  return (
    <div className="mt-4">
      <p className="mb-2 text-column text-fg-meta">{title}</p>
      {Object.entries(values).map(([key, value]) => (
        <DetailRow key={key} label={key} value={value} mono />
      ))}
    </div>
  );
}

function ExtraData({ extra }: { extra: EventPayload['extra'] }) {
  const t = useTranslations('events');
  if (!isNonEmpty(extra)) return null;

  return (
    <Section title={t('details.extraData')}>
      {Object.entries(extra).map(([key, value]) => (
        <DetailRow
          key={key}
          label={key}
          // An explicit null is a value the SDK sent, not a missing field.
          value={
            value === null
              ? 'null'
              : typeof value === 'object'
                ? value
                : String(value)
          }
        />
      ))}
    </Section>
  );
}

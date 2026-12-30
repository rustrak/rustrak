import { FactList } from '@rustrak/ui';
import type { ReactNode } from 'react';
import type {
  NetworkRequest,
  NetworkDetail as Side,
} from '@/features/replay/lib/frames';
import { useTranslations } from '@/shared/i18n/use-translations';
import { formatBytes } from '@/shared/lib/utils';

/**
 * One request in full, under its row: what it was, then what came back and
 * what it sent, as far as the SDK captured them. Bodies and headers beyond
 * the defaults need the URL in `networkDetailAllowUrls`, which is said once
 * when the SDK left them out for that.
 */
export function NetworkDetail({ request }: { request: NetworkRequest }) {
  const t = useTranslations('replays.network');
  const skipped = [request.request, request.response].some((side) =>
    side?.warnings.includes('URL_SKIPPED'),
  );
  const responseSize = request.response?.size ?? request.size;
  const facts: [string, ReactNode][] = [
    [t('url'), request.url],
    [t('type'), request.op],
    [t('method'), request.method],
    [t('status'), request.status ?? t('unknown')],
    [t('duration'), `${request.duration} ms`],
  ];
  if (request.request?.size !== undefined) {
    facts.push([t('requestSize'), formatBytes(request.request.size)]);
  }
  if (responseSize !== undefined) {
    facts.push([t('responseSize'), formatBytes(responseSize)]);
  }

  return (
    <div className="flex flex-col gap-4">
      <Facts rows={facts} />
      <Body title={t('responseBody')} side={request.response} />
      <Body title={t('requestBody')} side={request.request} />
      <Pairs title={t('query')} rows={query(request.url)} />
      <Pairs
        title={t('responseHeaders')}
        rows={Object.entries(request.response?.headers ?? {})}
      />
      <Pairs
        title={t('requestHeaders')}
        rows={Object.entries(request.request?.headers ?? {})}
      />
      {skipped ? <p className="text-fg-subtle">{t('urlSkipped')}</p> : null}
    </div>
  );
}

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section>
      <h3 className="mb-1.5 text-column text-fg-meta">{title}</h3>
      {children}
    </section>
  );
}

function Facts({ rows }: { rows: [string, ReactNode][] }) {
  return (
    <FactList
      facts={rows}
      className="gap-y-1"
      valueClassName="break-all font-mono text-fg-secondary text-mono"
    />
  );
}

/** A side's headers or the URL's parameters; nothing when there are none. */
function Pairs({ title, rows }: { title: string; rows: [string, string][] }) {
  return rows.length > 0 ? (
    <Section title={title}>
      <Facts rows={rows} />
    </Section>
  ) : null;
}

function query(url: string): [string, string][] {
  try {
    return [...new URL(url, 'http://x').searchParams];
  } catch {
    // A description that is no URL has no query to show.
    return [];
  }
}

function Body({ title, side }: { title: string; side?: Side }) {
  const t = useTranslations('replays.network');
  const notes = (side?.warnings ?? []).filter((w) => w !== 'URL_SKIPPED');
  if (side?.body === undefined && notes.length === 0) return null;
  return (
    <Section title={title}>
      {side?.body === undefined ? null : (
        <pre className="max-h-72 overflow-auto whitespace-pre-wrap break-all rounded-md border border-border-subtle bg-surface-code p-2.5 font-mono text-fg-secondary text-mono">
          {typeof side.body === 'string'
            ? side.body
            : JSON.stringify(side.body, null, 2)}
        </pre>
      )}
      {notes.map((note) => (
        <p key={note} className="mt-1.5 text-sev-warning-fg">
          {WARNINGS.has(note) ? t(`warning.${note}`) : note}
        </p>
      ))}
    </Section>
  );
}

/** The SDK's own words for what it could not keep, as Sentry explains them. */
const WARNINGS = new Set([
  'MAYBE_JSON_TRUNCATED',
  'TEXT_TRUNCATED',
  'BODY_PARSE_ERROR',
  'BODY_PARSE_TIMEOUT',
  'UNPARSEABLE_BODY_TYPE',
]);

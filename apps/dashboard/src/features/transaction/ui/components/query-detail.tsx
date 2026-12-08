import type { QueryDetailResponse } from '@rustrak/client';
import { Figure, FigureStrip } from '@rustrak/ui';
import type { ReactNode } from 'react';
import { useFormatter } from 'use-intl';
import {
  endpointHref,
  perMinute,
} from '@/features/transaction/model/endpoints';
import { useRelativeTime } from '@/shared/i18n/use-now';
import { useTranslations } from '@/shared/i18n/use-translations';
import { Link } from '@/shared/ui/components/link';
import { useDuration } from '@/shared/ui/hooks/use-duration';

/*
 * The pieces of one query's page, laid out as an endpoint's: how much it
 * runs and costs, how it moved, where it runs and its slowest calls.
 */

/** Three figures: how often it runs, how long it takes, what it costs. */
export function QueryFigures({
  query,
  windowHours,
}: {
  query: QueryDetailResponse;
  windowHours: number;
}) {
  const t = useTranslations('performance.queries');
  const format = useFormatter();
  const duration = useDuration();
  const figures: [string, ReactNode, ReactNode][] = [
    [
      t('columns.runs'),
      format.number(query.count, 'compact'),
      t('perMinute', {
        rate: format.number(perMinute(query.count, windowHours), {
          maximumFractionDigits: 2,
        }),
      }),
    ],
    [
      t('columns.avg'),
      duration(query.avg_ms),
      t('p95', { time: duration(query.p95_ms) }),
    ],
    [t('columns.total'), duration(query.total_ms), null],
  ];
  return (
    <FigureStrip className="grid-cols-1 sm:grid-cols-3">
      {figures.map(([label, value, footnote]) => (
        <Figure key={label} label={label} value={value} footnote={footnote} />
      ))}
    </FigureStrip>
  );
}

/** The endpoints and jobs it runs in, each opening its own page. */
export function QueryEndpoints({
  projectId,
  query,
  scope,
}: {
  projectId: number;
  query: QueryDetailResponse;
  scope: { period?: string; environment?: string };
}) {
  const t = useTranslations('performance.queries');
  const format = useFormatter();
  const duration = useDuration();
  if (query.transactions.length === 0) {
    return <p className="px-5 text-fg-subtle text-meta">{t('noEndpoints')}</p>;
  }
  return (
    <table className="w-full text-meta">
      <thead>
        <tr className="text-left text-column text-fg-meta">
          <th className="px-5 pb-2 font-normal">{t('endpoint')}</th>
          <th className="pb-2 text-right font-normal">{t('columns.runs')}</th>
          <th className="px-5 pb-2 text-right font-normal">
            {t('columns.total')}
          </th>
        </tr>
      </thead>
      <tbody className="divide-y divide-border-divider border-border-divider border-t">
        {query.transactions.map((row) => (
          <tr
            key={`${row.op ?? ''} ${row.transaction_name}`}
            className="relative hover:bg-surface-hover"
          >
            <td className="max-w-0 px-5 py-2.5">
              <Link
                href={endpointHref(
                  projectId,
                  { name: row.transaction_name, op: row.op },
                  scope,
                )}
                className="flex min-w-0 items-baseline gap-2 after:absolute after:inset-0"
              >
                <span className="truncate font-mono text-fg text-mono-sm">
                  {row.transaction_name}
                </span>
                {row.op ? (
                  <span className="shrink-0 text-fg-subtle">{row.op}</span>
                ) : null}
              </Link>
            </td>
            <td className="py-2.5 text-right text-fg-secondary tabular-nums">
              {format.number(row.count, 'compact')}
            </td>
            <td className="px-5 py-2.5 text-right text-fg-secondary tabular-nums">
              {duration(row.total_ms)}
            </td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

/** Its slowest calls: how long, the query as it ran, where and when. */
export function QuerySlowest({
  projectId,
  query,
}: {
  projectId: number;
  query: QueryDetailResponse;
}) {
  const t = useTranslations('performance.queries');
  const duration = useDuration();
  const relativeTime = useRelativeTime();
  return (
    <ul className="divide-y divide-border-divider border-border-divider border-t text-meta">
      {query.slowest.map((call) => {
        const body = (
          <>
            <span className="w-16 shrink-0 text-right font-mono text-fg text-mono-sm tabular-nums">
              {duration(call.duration_ms)}
            </span>
            <span className="flex min-w-0 flex-1 flex-col gap-0.5">
              <span
                className="truncate font-mono text-fg-secondary text-mono-sm"
                title={call.description}
              >
                {call.description}
              </span>
              <span className="truncate text-fg-subtle">
                {call.transaction_name ?? t('standalone')}
              </span>
            </span>
            <span className="shrink-0 text-fg-subtle">
              {relativeTime(new Date(call.timestamp))}
            </span>
          </>
        );
        return (
          <li key={call.span_id} className="relative hover:bg-surface-hover">
            {call.transaction_id ? (
              // The transaction's page, where the call sits in its trace.
              <Link
                href={`/projects/${projectId}/performance/${call.transaction_id}`}
                className="flex items-center gap-3 px-5 py-2.5"
              >
                {body}
              </Link>
            ) : (
              <span className="flex items-center gap-3 px-5 py-2.5">
                {body}
              </span>
            )}
          </li>
        );
      })}
    </ul>
  );
}

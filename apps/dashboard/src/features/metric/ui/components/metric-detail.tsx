import type {
  MetricAggregate,
  MetricSample,
  MetricSummary,
  MetricType,
} from '@rustrak/client';
import {
  Button,
  ChevronLeftIcon,
  ChevronRightIcon,
  cn,
  FactList,
  Figure,
  FigureStrip,
  focusRingInset,
  Text,
} from '@rustrak/ui';
import { useQuery } from '@tanstack/react-query';
import { Fragment, type ReactNode } from 'react';
import { useFormatter } from 'use-intl';
import { metricQueries } from '@/features/metric/api/queries';
import {
  FIGURES,
  keepsUnit,
  nextSort,
  type SampleSort,
  sampleAttributes,
  unitSuffix,
} from '@/features/metric/model/metric-view';
import { useRelativeTime } from '@/shared/i18n/use-now';
import { useTranslations } from '@/shared/i18n/use-translations';
import { AttributeGroups } from '@/shared/ui/components/attribute-groups';
import { Fact, Narrow } from '@/shared/ui/components/fact';
import { Link } from '@/shared/ui/components/link';

/*
 * The pieces of a metric's page, laid out as an endpoint's: the figures and
 * how it moved in the reading column, the samples under them, the facts and
 * the attributes in the rail.
 */

/** A value as the metric's samples are read: the number, then its unit. */
function useValue() {
  const format = useFormatter();
  return (value: number, unit: string | null, aggregate?: MetricAggregate) => {
    const suffix = aggregate && !keepsUnit(aggregate) ? '' : unitSuffix(unit);
    // A rate under 1 keeps its significant digits: 0.0012/s is not 0.
    const digits =
      value !== 0 && Math.abs(value) < 1
        ? { maximumSignificantDigits: 2 }
        : { maximumFractionDigits: 2 };
    return `${format.number(value, digits)}${suffix ? ` ${suffix}` : ''}`;
  };
}

export function MetricFigures({
  type,
  samples,
  values,
  unit,
}: {
  type: MetricType;
  /** The samples the window holds, as filtered. */
  samples: number;
  /** `FIGURES[type]`'s values, in its order. */
  values: (number | null)[];
  unit: string | null;
}) {
  const t = useTranslations('metrics');
  const format = useFormatter();
  const value = useValue();
  return (
    <FigureStrip className="grid-cols-2 xl:grid-cols-4">
      <Figure
        label={t('columns.samples')}
        value={format.number(samples, 'compact')}
      />
      {FIGURES[type].map((aggregate, index) => {
        const v = values[index];
        return (
          <Figure
            key={aggregate}
            label={t(`aggregates.${aggregate}`)}
            value={
              v === null || v === undefined ? '—' : value(v, unit, aggregate)
            }
          />
        );
      })}
    </FigureStrip>
  );
}

/** The metric's facts, one per line, as on an endpoint's rail. */
export function MetricFacts({
  metric,
  environment,
}: {
  metric: MetricSummary;
  environment?: string;
}) {
  const t = useTranslations('metrics');
  const format = useFormatter();
  const relativeTime = useRelativeTime();
  const last = new Date(metric.last_seen);
  const facts: [string, ReactNode][] = [
    [t('columns.type'), t(`types.${metric.metric_type}`)],
    [t('columns.unit'), metric.unit ?? '—'],
    [t('detail.environment'), environment ?? t('detail.allEnvironments')],
    [t('columns.samples'), format.number(metric.count)],
    [
      t('columns.lastSeen'),
      <span title={format.dateTime(last, 'dateTime')}>
        {relativeTime(last)}
      </span>,
    ],
  ];
  return (
    <FactList
      facts={facts}
      className="gap-y-2.5"
      valueClassName="truncate text-right text-fg-secondary tabular-nums"
    />
  );
}

/**
 * The attributes the metric's samples carry: a click splits the chart by
 * one, a second click joins it again.
 */
export function MetricAttributes({
  keys,
  group,
  onGroup,
}: {
  keys: string[];
  group: string | undefined;
  onGroup: (key: string | undefined) => void;
}) {
  const t = useTranslations('metrics');
  if (keys.length === 0) {
    return <p className="text-fg-subtle text-meta">{t('detail.noKeys')}</p>;
  }
  return (
    <ul className="-mx-2 flex flex-col">
      {keys.map((key) => (
        <li key={key}>
          <button
            type="button"
            aria-pressed={key === group}
            title={t('detail.groupByKey', { key })}
            onClick={() => onGroup(key === group ? undefined : key)}
            className={cn(
              'flex h-7 w-full items-center justify-between gap-2 rounded-md px-2 text-left font-mono text-mono-sm',
              focusRingInset,
              key === group
                ? 'bg-surface-selected text-fg'
                : 'text-fg-secondary hover:bg-surface-hover hover:text-fg',
            )}
          >
            <span className="truncate">{key}</span>
            {key === group ? (
              <span className="shrink-0 font-sans text-fg-subtle text-meta">
                {t('detail.grouped')}
              </span>
            ) : null}
          </button>
        </li>
      ))}
    </ul>
  );
}

/** The chart's categorical colours, in its order. */
const COLOURS = [
  'var(--chart-1)',
  'var(--chart-2)',
  'var(--chart-3)',
  'var(--chart-4)',
  'var(--chart-5)',
];

/**
 * The metric folded over the window per value of the attribute it is split
 * by, Sentry's aggregates table: a value the chart draws carries its line's
 * colour.
 */
export function GroupBreakdown({
  rows,
  aggregates,
  group,
  charted,
  unit,
}: {
  rows: { group: string | null; values: (number | null)[] }[];
  aggregates: MetricAggregate[];
  group: string;
  /** The groups the chart draws, in its order. */
  charted: (string | null)[];
  unit: string | null;
}) {
  const t = useTranslations('metrics');
  const value = useValue();
  if (rows.length === 0) {
    return <p className="px-5 text-fg-subtle text-meta">{t('emptyWindow')}</p>;
  }
  return (
    <table className="w-full text-meta">
      <thead>
        <tr className="text-left text-column text-fg-meta">
          <th className="px-5 pb-2 font-mono font-normal">{group}</th>
          {aggregates.map((aggregate) => (
            <th
              key={aggregate}
              className="pb-2 pl-4 text-right font-normal last:pr-5"
            >
              {t(`aggregates.${aggregate}`)}
            </th>
          ))}
        </tr>
      </thead>
      <tbody className="divide-y divide-border-divider border-border-divider border-t">
        {rows.map((row) => {
          const line = charted.indexOf(row.group);
          return (
            <tr key={row.group ?? ''}>
              <td className="max-w-0 truncate px-5 py-2.5 font-mono text-fg text-mono-sm">
                {row.group ?? (
                  <span className="text-fg-ghost">{t('noValue')}</span>
                )}
              </td>
              {aggregates.map((aggregate, index) => {
                const v = row.values[index] ?? null;
                const colour =
                  line >= 0 ? COLOURS[index * charted.length + line] : null;
                return (
                  <td
                    key={aggregate}
                    className="w-32 py-2.5 pl-4 text-right text-fg-secondary tabular-nums last:pr-5"
                  >
                    <span className="inline-flex items-center gap-2">
                      {colour ? (
                        <span
                          aria-hidden="true"
                          className="size-2 rounded-pill"
                          style={{ backgroundColor: colour }}
                        />
                      ) : null}
                      {v === null ? '—' : value(v, unit, aggregate)}
                    </span>
                  </td>
                );
              })}
            </tr>
          );
        })}
      </tbody>
    </table>
  );
}

/**
 * The samples as a table, as an endpoint's slowest are: what each measured,
 * with a bar against the page's largest, what it was sent with, where and
 * when. Value and time sort; a row opens the sample under it.
 */
export function SampleTable({
  projectId,
  rows,
  sort,
  selectedId,
  onSelect,
  onSort,
  onFilter,
  onEnvironment,
}: {
  projectId: number;
  rows: MetricSample[];
  sort: SampleSort;
  selectedId: string | undefined;
  onSelect: (id: string | undefined) => void;
  onSort: (sort: SampleSort) => void;
  onFilter: (key: string, value: string) => void;
  onEnvironment: (environment: string) => void;
}) {
  const t = useTranslations('metrics');
  const relativeTime = useRelativeTime();
  const value = useValue();
  if (rows.length === 0) {
    return <p className="px-5 text-fg-subtle text-meta">{t('emptyWindow')}</p>;
  }
  const largest = Math.max(...rows.map((r) => Math.abs(r.value)), 1);

  return (
    <table className="w-full table-fixed text-meta">
      <thead>
        <tr className="text-left text-column text-fg-meta">
          <th className="w-2/5 px-5 pb-2 font-normal">
            <SortHead column="value" sort={sort} onSort={onSort}>
              {t('columns.value')}
            </SortHead>
          </th>
          <th className="pb-2 font-normal">{t('columns.attributes')}</th>
          <th className="hidden w-28 pb-2 font-normal md:table-cell">
            {t('detail.environment')}
          </th>
          <th className="hidden w-24 pb-2 font-normal md:table-cell">
            {t('columns.trace')}
          </th>
          <th className="w-40 px-5 pb-2 font-normal">
            <SortHead column="timestamp" sort={sort} onSort={onSort} end>
              {t('columns.time')}
            </SortHead>
          </th>
        </tr>
      </thead>
      <tbody className="divide-y divide-border-divider border-border-divider border-t">
        {rows.map((row) => {
          const open = row.id === selectedId;
          return (
            <Fragment key={row.id}>
              {/* The whole row opens the sample: the value's button
                  stretches over it, as an endpoint's link does. */}
              <tr
                className={cn(
                  'relative',
                  open ? 'bg-surface-selected' : 'hover:bg-surface-hover',
                )}
              >
                <td className="px-5 py-2.5">
                  <button
                    type="button"
                    aria-expanded={open}
                    onClick={() => onSelect(open ? undefined : row.id)}
                    className={cn(
                      'flex w-full items-center gap-3 text-left after:absolute after:inset-0',
                      focusRingInset,
                    )}
                  >
                    <span className="w-24 shrink-0 truncate text-right font-mono text-fg text-mono-sm tabular-nums">
                      {value(row.value, row.unit)}
                    </span>
                    <span className="h-1.5 min-w-0 flex-1 overflow-hidden rounded-pill bg-surface-chip">
                      <span
                        className="block h-full rounded-pill bg-chart-1"
                        style={{
                          width: `${(Math.abs(row.value) / largest) * 100}%`,
                        }}
                      />
                    </span>
                  </button>
                </td>
                <td className="truncate py-2.5 font-mono text-fg-secondary text-mono-sm">
                  {sampleAttributes(row.attributes) || '—'}
                </td>
                <td className="hidden truncate py-2.5 text-fg-secondary md:table-cell">
                  {row.environment || '—'}
                </td>
                <td className="hidden py-2.5 font-mono text-fg-subtle text-mono-sm md:table-cell">
                  {row.trace_id.slice(0, 8)}
                </td>
                <td className="truncate whitespace-nowrap px-5 py-2.5 text-right text-fg-subtle">
                  {relativeTime(new Date(row.timestamp))}
                </td>
              </tr>
              {open ? (
                <tr>
                  <td colSpan={5} className="p-0">
                    <SampleDetail
                      projectId={projectId}
                      sample={row}
                      onFilter={onFilter}
                      onEnvironment={onEnvironment}
                    />
                  </td>
                </tr>
              ) : null}
            </Fragment>
          );
        })}
      </tbody>
    </table>
  );
}

/** A column head that sorts the samples by it, with DataTable's arrow. */
function SortHead({
  column,
  sort,
  onSort,
  end,
  children,
}: {
  column: 'timestamp' | 'value';
  sort: SampleSort;
  onSort: (sort: SampleSort) => void;
  end?: boolean;
  children: string;
}) {
  const t = useTranslations('metrics');
  const arrow = sort === `-${column}` ? '↓' : sort === column ? '↑' : null;
  return (
    <button
      type="button"
      onClick={() => onSort(nextSort(sort, column))}
      title={t('sortBy', { column: children })}
      className={cn(
        'inline-flex items-center gap-1 rounded-sm hover:text-fg',
        focusRingInset,
        end && 'w-full justify-end',
        arrow && 'text-fg-secondary',
      )}
    >
      {children}
      {arrow ? <span aria-hidden="true">{arrow}</span> : null}
    </button>
  );
}

/**
 * One sample in full, under its row as a log line opens: when and where,
 * its trace and what else that trace holds, and every attribute, each one a
 * filter away.
 */
function SampleDetail({
  projectId,
  sample,
  onFilter,
  onEnvironment,
}: {
  projectId: number;
  sample: MetricSample;
  onFilter: (key: string, value: string) => void;
  onEnvironment: (environment: string) => void;
}) {
  const t = useTranslations('metrics');
  const format = useFormatter();
  const relativeTime = useRelativeTime();
  const at = new Date(sample.timestamp);

  return (
    <div className="flex flex-col gap-3 border-border-divider border-t bg-surface px-5 py-3">
      <dl className="grid grid-cols-[repeat(auto-fill,minmax(15rem,1fr))] gap-2">
        <Fact label={t('detail.time')}>
          <span className="truncate" title={relativeTime(at)}>
            {format.dateTime(at, 'precise')}
          </span>
        </Fact>
        {sample.environment ? (
          <Fact label={t('detail.environment')}>
            <Narrow
              label={t('detail.sameEnvironment')}
              onClick={() =>
                sample.environment && onEnvironment(sample.environment)
              }
            >
              {sample.environment}
            </Narrow>
          </Fact>
        ) : null}
        <Fact label={t('detail.trace')}>
          <span className="truncate" title={sample.trace_id}>
            {sample.trace_id}
          </span>
        </Fact>
        {sample.span_id ? (
          <Fact label={t('detail.span')}>
            <span className="truncate">{sample.span_id}</span>
          </Fact>
        ) : null}
      </dl>
      <TraceSummary projectId={projectId} traceId={sample.trace_id} />
      <AttributeGroups attributes={sample.attributes} onFilter={onFilter} />
    </div>
  );
}

/**
 * What else the sample's trace holds, Sentry's trace summary, in one line:
 * the logs open on the logs page; a count the reader may not see is left
 * out.
 */
function TraceSummary({
  projectId,
  traceId,
}: {
  projectId: number;
  traceId: string;
}) {
  const t = useTranslations('metrics');
  const summary = useQuery(metricQueries.traceSummary(projectId, traceId));
  if (summary.isError) {
    return (
      <Text variant="meta" tone="subtle">
        {t('detail.summaryFailed')}
      </Text>
    );
  }
  // Its own height while it loads: "in this trace" with nothing after it
  // would read as a trace that holds nothing.
  if (summary.isPending) return <p className="min-h-5" />;
  const counts = summary.data;
  const parts: [string, ReactNode][] = counts
    ? (
        [
          [
            'errors',
            counts.errors !== null &&
              t('detail.errors', { count: counts.errors }),
          ],
          [
            'logs',
            counts.logs !== null && (
              <Link
                href={`/projects/${projectId}/logs?trace=${encodeURIComponent(traceId)}`}
                className="text-fg-secondary underline-offset-2 hover:text-fg hover:underline"
              >
                {t('detail.logs', { count: counts.logs })}
              </Link>
            ),
          ],
          [
            'spans',
            counts.spans !== null && t('detail.spans', { count: counts.spans }),
          ],
          [
            'metrics',
            counts.metrics !== null &&
              t('detail.metrics', { count: counts.metrics }),
          ],
        ] satisfies [string, ReactNode][]
      ).filter(([, part]) => Boolean(part))
    : [];
  return (
    <p className="flex min-h-5 flex-wrap items-center gap-x-2 text-fg-subtle text-meta">
      <span>{t('detail.inTrace')}</span>
      {parts.map(([key, part], index) => (
        <Fragment key={key}>
          {index > 0 ? <span aria-hidden="true">·</span> : null}
          <span className="text-fg-secondary">{part}</span>
        </Fragment>
      ))}
    </p>
  );
}

/** Older and newer pages of samples, in a panel's footer. */
export function SamplePages({
  page,
  totalPages,
  isPending,
  onPageChange,
}: {
  page: number;
  totalPages: number;
  isPending: boolean;
  onPageChange: (page: number) => void;
}) {
  const t = useTranslations('metrics');
  return (
    <div className="flex items-center justify-between gap-2">
      <Text variant="meta" tone="subtle">
        {t('pageOf', { page, total: totalPages })}
      </Text>
      <div className="flex gap-1">
        <Button
          size="sm"
          variant="ghost"
          icon={ChevronLeftIcon}
          aria-label={t('previousPage')}
          disabled={isPending || page <= 1}
          onClick={() => onPageChange(page - 1)}
        />
        <Button
          size="sm"
          variant="ghost"
          icon={ChevronRightIcon}
          aria-label={t('nextPage')}
          disabled={isPending || page >= totalPages}
          onClick={() => onPageChange(page + 1)}
        />
      </div>
    </div>
  );
}

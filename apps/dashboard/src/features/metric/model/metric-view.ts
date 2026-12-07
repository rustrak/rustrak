import type {
  MetricAggregate,
  MetricSummary,
  MetricTimeseries,
  MetricType,
} from '@rustrak/client';
import type { DataTableQuery } from '@rustrak/ui';

export const METRIC_TYPES: readonly MetricType[] = [
  'counter',
  'gauge',
  'distribution',
];

/**
 * What each type can be folded into, Sentry's Explore → Metrics set, the
 * default first: a counter's total, a gauge's level, a distribution's tail.
 */
export const AGGREGATES: Record<MetricType, readonly MetricAggregate[]> = {
  counter: ['sum', 'per_second', 'per_minute'],
  gauge: ['avg', 'min', 'max', 'sum', 'count', 'per_second', 'per_minute'],
  distribution: [
    'p95',
    'p50',
    'p75',
    'p90',
    'p99',
    'avg',
    'sum',
    'min',
    'max',
    'count',
    'per_second',
    'per_minute',
  ],
};

/**
 * Sentry's aggregate groups: several of the percentiles (a distribution's,
 * with avg, min and max) or of a gauge's stats can share a chart; any other
 * group holds one at a time.
 */
const SHARED_GROUPS: Record<MetricType, readonly MetricAggregate[]> = {
  counter: [],
  gauge: ['min', 'max', 'avg'],
  distribution: ['p50', 'p75', 'p90', 'p95', 'p99', 'avg', 'min', 'max'],
};

/**
 * The aggregates `wanted` names (`p50,p99`) that `type` has, as Sentry lets
 * them share a chart: those of the last one's group if it is shared, else
 * the last alone, five at most as the chart has five colours (the latest
 * picks). The type's default when none is left.
 */
export function aggregatesFor(
  type: MetricType,
  wanted: string | undefined,
): MetricAggregate[] {
  const allowed = AGGREGATES[type];
  const valid = [
    ...new Set(
      (wanted ?? '')
        .split(',')
        .filter((a): a is MetricAggregate =>
          (allowed as readonly string[]).includes(a),
        ),
    ),
  ];
  const last = valid.at(-1);
  if (!last) return [allowed[0] ?? 'sum'];
  const shared = SHARED_GROUPS[type];
  return shared.includes(last)
    ? valid.filter((a) => shared.includes(a)).slice(-5)
    : [last];
}

/** `wanted` when the type has it, else the type's default. */
export function aggregateFor(
  type: MetricType,
  wanted: MetricAggregate | undefined,
): MetricAggregate {
  const allowed = AGGREGATES[type];
  return wanted && allowed.includes(wanted) ? wanted : (allowed[0] ?? 'sum');
}

/** How the chart draws the series, as Sentry lets a panel choose. */
export const CHART_KINDS = ['area', 'bars'] as const;
export type ChartKind = (typeof CHART_KINDS)[number];

/** The samples' orders: Sentry sorts them by value or by time. */
export const SAMPLE_SORTS = [
  '-timestamp',
  'timestamp',
  '-value',
  'value',
] as const;
export type SampleSort = (typeof SAMPLE_SORTS)[number];

/**
 * The order after a click on `column`'s head: the other way round when it
 * already sorts the samples, else largest or newest first.
 */
export function nextSort(
  sort: SampleSort,
  column: 'timestamp' | 'value',
): SampleSort {
  return sort === `-${column}` ? column : `-${column}`;
}

/**
 * The figures a type is read by over the window, after its sample count: a
 * counter's total and rate, a gauge's level and range, a distribution's tail.
 */
export const FIGURES: Record<MetricType, readonly MetricAggregate[]> = {
  counter: ['sum', 'per_minute'],
  gauge: ['avg', 'min', 'max'],
  distribution: ['p50', 'p95', 'p99'],
};

export interface MetricRef {
  name: string;
  metric_type: MetricType;
  /**
   * Sentry tells a metric by its unit too: `null` for samples sent without
   * one, absent for any (a link made before units were told apart).
   */
  unit?: string | null;
}

/**
 * One metric as a single value, for a picker: the type, the name, then the
 * unit (`none` for no unit) when known. A name holds no `:` (Relay keeps
 * `[A-Za-z0-9_.]`), and neither does a unit, so the split is exact.
 */
export function metricId(metric: MetricRef): string {
  const id = `${metric.metric_type}:${metric.name}`;
  return metric.unit === undefined ? id : `${id}:${metric.unit ?? 'none'}`;
}

export function metricFromId(id: string): MetricRef | undefined {
  const [type, name, unit, ...rest] = id.split(':');
  const metric_type = METRIC_TYPES.find((t) => t === type);
  if (!(metric_type && name) || rest.length > 0) return undefined;
  if (unit === undefined) return { name, metric_type };
  return { name, metric_type, unit: unit === 'none' ? null : unit };
}

/** Whether `metric` is the one `ref` names: a ref of any unit takes them all. */
export function matchesMetric(ref: MetricRef, metric: MetricRef): boolean {
  return (
    ref.name === metric.name &&
    ref.metric_type === metric.metric_type &&
    (ref.unit === undefined || ref.unit === metric.unit)
  );
}

/** The `unit` the API takes: `none` for no unit, absent for any. */
export function unitParam(metric: MetricRef): string | undefined {
  return metric.unit === undefined ? undefined : (metric.unit ?? 'none');
}

export interface AttributeFilter {
  key: string;
  value: string;
}

/**
 * The `query` parameter read as filters, as the server parses it: `key:value`
 * pairs, a value quoted when it holds a space. A query the server would
 * refuse reads as no filter at all.
 */
export function fromQuery(query: string | undefined): AttributeFilter[] {
  const text = (query ?? '').trim();
  // One pair at a time, each where the last ended: a key, then a quoted or a
  // bare value, then the space before the next.
  const pair = /([^\s:"]+):(?:"([^"]*)"|(\S*))(?:\s+|$)/y;
  const pairs: AttributeFilter[] = [];
  while (pair.lastIndex < text.length) {
    const match = pair.exec(text);
    if (!match?.[1]) return [];
    pairs.push({ key: match[1], value: match[2] ?? match[3] ?? '' });
  }
  return pairs;
}

/** The filters as the `query` parameter; `undefined` for none. */
export function toQuery(filters: AttributeFilter[]): string | undefined {
  if (filters.length === 0) return undefined;
  return filters
    .map(({ key, value }) =>
      value === '' || /\s/.test(value)
        ? `${key}:"${value}"`
        : `${key}:${value}`,
    )
    .join(' ');
}

/**
 * The series as chart rows, one per bucket, each series under its own key
 * (`s0`, `s1`...), since a group's value is any text. A gap stays `null`,
 * which the chart draws as a break.
 */
export function chartRows(timeseries: MetricTimeseries) {
  const keys = timeseries.series.map((_, i) => `s${i}`);
  const rows = new Map<number, Record<string, number | null>>();
  timeseries.series.forEach((series, i) => {
    for (const point of series.points) {
      const t = Date.parse(point.bucket);
      const row = rows.get(t) ?? { t };
      row[`s${i}`] = point.value;
      rows.set(t, row);
    }
  });
  return {
    keys,
    groups: timeseries.series.map((s) => s.group),
    data: [...rows.values()],
  };
}

const UNIT_SUFFIX: Record<string, string> = {
  nanosecond: 'ns',
  microsecond: 'µs',
  millisecond: 'ms',
  second: 's',
  minute: 'min',
  hour: 'h',
  day: 'd',
  week: 'wk',
  bit: 'bit',
  byte: 'B',
  kilobyte: 'KB',
  kibibyte: 'KiB',
  megabyte: 'MB',
  mebibyte: 'MiB',
  gigabyte: 'GB',
  gibibyte: 'GiB',
  terabyte: 'TB',
  tebibyte: 'TiB',
  petabyte: 'PB',
  pebibyte: 'PiB',
  exabyte: 'EB',
  exbibyte: 'EiB',
  percent: '%',
  ratio: '',
};

/** The short form of a unit Relay keeps, written after a value. */
export function unitSuffix(unit: string | null | undefined): string {
  return unit ? (UNIT_SUFFIX[unit] ?? '') : '';
}

/**
 * A sample's own attributes in one line, `key=value`, sorted. The SDK's
 * `sentry.*` ones (environment, release, SDK) say the same on every sample,
 * so they are left out.
 */
export function sampleAttributes(attributes: unknown): string {
  return Object.entries((attributes ?? {}) as Record<string, unknown>)
    .filter(([key]) => !key.startsWith('sentry.'))
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([key, raw]) => {
      const value =
        raw !== null && typeof raw === 'object' && 'value' in raw
          ? (raw as { value: unknown }).value
          : raw;
      return `${key}=${typeof value === 'string' ? value : JSON.stringify(value)}`;
    })
    .join(' ');
}

/**
 * Whether `aggregate`'s values carry the samples' unit: a count or a rate
 * of samples does not, and neither does a counter's rate.
 */
export function keepsUnit(aggregate: MetricAggregate): boolean {
  return !['count', 'per_second', 'per_minute'].includes(aggregate);
}

/**
 * The search bar's own keys. An attribute of the same name cannot be
 * filtered on from the bar; Sentry reserves the same words.
 */
export const BAR_KEYS = ['metric', 'aggregate', 'group'] as const;

/** What the address chose: absent is the default, and shows no chip. */
export interface BarState {
  /** `type:name`, see `metricId`. */
  metric?: string;
  /** One aggregate or several, comma separated (`p50,p99`). */
  agg?: string;
  group?: string;
  /** The attribute filters, `key:value` pairs. */
  q?: string;
}

type BarFilter = { id: string; value: unknown };

/**
 * A metric as the bar writes it: its name, which is what a reader types,
 * and `type:name` only for a name sent as more than one type.
 */
export function barMetric(metric: MetricRef, metrics: MetricRef[]): string {
  const sameName = metrics.filter((m) => m.name === metric.name).length;
  return sameName > 1 ? metricId(metric) : metric.name;
}

/** A metric the bar names, by its name or `type:name`. */
function fromBarMetric(
  value: string,
  metrics: MetricRef[],
): MetricRef | undefined {
  return metricFromId(value) ?? metrics.find((m) => m.name === value);
}

/**
 * What the search bar holds: only what the reader chose. The defaults (the
 * first metric, its type's aggregate) are no filter, and as chips they read
 * as one; the chart's title says what is shown.
 */
export function barFilters(state: BarState, metrics: MetricRef[]): BarFilter[] {
  const chosen = state.metric ? metricFromId(state.metric) : undefined;
  return [
    ...(chosen ? [{ id: 'metric', value: [barMetric(chosen, metrics)] }] : []),
    ...(state.agg ? [{ id: 'aggregate', value: state.agg.split(',') }] : []),
    ...(state.group ? [{ id: 'group', value: [state.group] }] : []),
    ...fromQuery(state.q).map(({ key, value }) => ({ id: key, value })),
  ];
}

/**
 * The bar's chips as the address: a removed chip is the default again, and
 * another metric starts over, since its attributes are others.
 */
export function fromBar(
  filters: BarFilter[],
  shown: MetricRef,
  metrics: MetricRef[],
): BarState {
  const one = (id: string) => {
    const value = filters.find((f) => f.id === id)?.value;
    return Array.isArray(value) ? (value[0] as string | undefined) : undefined;
  };
  const named = one('metric');
  const chosen = named ? fromBarMetric(named, metrics) : undefined;
  const metric = chosen ?? shown;
  if (metricId(metric) !== metricId(shown)) return { metric: metricId(metric) };
  const picked = filters.find((f) => f.id === 'aggregate')?.value;
  const aggregates = aggregatesFor(
    metric.metric_type,
    Array.isArray(picked) ? picked.join(',') : undefined,
  ).join(',');
  const q = toQuery(
    filters
      .filter((f) => !(BAR_KEYS as readonly string[]).includes(f.id))
      .map((f) => ({ key: f.id, value: String(f.value ?? '') })),
  );
  return {
    ...(chosen && { metric: metricId(chosen) }),
    ...(aggregates !== AGGREGATES[metric.metric_type][0] && {
      agg: aggregates,
    }),
    ...(one('group') && { group: one('group') }),
    ...(q && { q }),
  };
}

/** The list's sortable columns. */
export const LIST_SORTS = ['name', 'count', 'last_seen'] as const;

/**
 * One page of the metrics list as the table asks for it: the API sends the
 * window's metrics whole, so the name search, the `type:` filter, the order
 * and the page are the table's. A tie keeps the name order.
 */
export function metricsPage(metrics: MetricSummary[], query: DataTableQuery) {
  const text = query.search.trim().toLowerCase();
  const types = query.filters.find((f) => f.id === 'type')?.value;
  const kept = metrics.filter(
    (m) =>
      m.name.toLowerCase().includes(text) &&
      (!Array.isArray(types) ||
        types.length === 0 ||
        types.includes(m.metric_type)),
  );
  const sort = query.sorting[0];
  const by = (m: MetricSummary) =>
    sort?.id === 'count'
      ? m.count
      : sort?.id === 'last_seen'
        ? Date.parse(m.last_seen)
        : 0;
  const sorted = [...kept].sort((a, b) => {
    const order = sort && sort.id !== 'name' ? by(a) - by(b) : 0;
    const named = order || a.name.localeCompare(b.name);
    return sort?.desc ? -named : named;
  });
  const { pageIndex, pageSize } = query.pagination;
  return {
    items: sorted.slice(pageIndex * pageSize, (pageIndex + 1) * pageSize),
    total: kept.length,
  };
}

/**
 * How far a count moved since the window before, relative. `null` with
 * nothing to compare: the window before held none.
 */
export function change(current: number, previous: number): number | null {
  return previous > 0 ? (current - previous) / previous : null;
}

/**
 * The metrics that sent the most samples in the window, with their share of
 * them all: the overview's most active, as the performance page ranks its
 * queries by their share of the time.
 */
export function topMetrics<T extends { counts: number[] }>(
  trends: T[],
  count: number,
) {
  const totals = trends.map((trend) => ({
    trend,
    samples: trend.counts.reduce((sum, n) => sum + n, 0),
  }));
  const all = totals.reduce((sum, t) => sum + t.samples, 0);
  return totals
    .filter((t) => t.samples > 0)
    .sort((a, b) => b.samples - a.samples)
    .slice(0, count)
    .map((t) => ({ ...t, share: t.samples / all }));
}

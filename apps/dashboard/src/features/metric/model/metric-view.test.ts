import { describe, expect, it } from 'vitest';
import {
  AGGREGATES,
  aggregateFor,
  aggregatesFor,
  barFilters,
  change,
  chartRows,
  fromBar,
  fromQuery,
  matchesMetric,
  metricFromId,
  metricId,
  metricsPage,
  nextSort,
  sampleAttributes,
  topMetrics,
  toQuery,
  unitParam,
  unitSuffix,
} from './metric-view';

describe('aggregateFor', () => {
  it('offers each type only what Sentry offers it', () => {
    expect(AGGREGATES.counter).toEqual(['sum', 'per_second', 'per_minute']);
    expect(AGGREGATES.gauge).toEqual([
      'avg',
      'min',
      'max',
      'sum',
      'count',
      'per_second',
      'per_minute',
    ]);
    expect(AGGREGATES.distribution).toContain('p95');
    expect(AGGREGATES.distribution).toContain('count');
  });

  it('keeps an aggregate the type has, else falls back to its default', () => {
    expect(aggregateFor('distribution', 'p50')).toBe('p50');
    expect(aggregateFor('distribution', undefined)).toBe('p95');
    // A link made on a distribution, opened on a counter.
    expect(aggregateFor('counter', 'p95')).toBe('sum');
    expect(aggregateFor('gauge', 'p95')).toBe('avg');
  });
});

describe('aggregatesFor', () => {
  it('keeps several of one Sentry group: percentiles, or a gauge stats', () => {
    expect(aggregatesFor('distribution', 'p50,p99,max')).toEqual([
      'p50',
      'p99',
      'max',
    ]);
    expect(aggregatesFor('gauge', 'min,max')).toEqual(['min', 'max']);
  });

  it('keeps the five latest picks, one per chart colour', () => {
    expect(
      aggregatesFor('distribution', 'p50,p75,p90,p95,p99,avg,min,max'),
    ).toEqual(['p95', 'p99', 'avg', 'min', 'max']);
  });

  it('keeps only the last pick when it is of another group, as Sentry does', () => {
    expect(aggregatesFor('distribution', 'p50,sum')).toEqual(['sum']);
    expect(aggregatesFor('distribution', 'sum,p50')).toEqual(['p50']);
    expect(aggregatesFor('counter', 'sum,per_minute')).toEqual(['per_minute']);
    expect(aggregatesFor('distribution', 'sum,count')).toEqual(['count']);
  });

  it('drops what the type has not, and falls back to its default', () => {
    expect(aggregatesFor('counter', undefined)).toEqual(['sum']);
    expect(aggregatesFor('counter', 'p95')).toEqual(['sum']);
    expect(aggregatesFor('gauge', 'p95,min')).toEqual(['min']);
  });
});

describe('metric ids', () => {
  it('name a metric by type and name, both read back', () => {
    const id = metricId({ name: 'api.latency', metric_type: 'distribution' });
    expect(metricFromId(id)).toEqual({
      name: 'api.latency',
      metric_type: 'distribution',
    });
    expect(metricFromId('nonsense')).toBeUndefined();
    expect(metricFromId('set:x')).toBeUndefined();
  });

  it('carry the unit, as Sentry tells a metric by it too', () => {
    for (const unit of ['millisecond', null]) {
      const ref = { name: 'api.latency', metric_type: 'gauge' as const, unit };
      expect(metricId(ref)).toBe(`gauge:api.latency:${unit ?? 'none'}`);
      expect(metricFromId(metricId(ref))).toEqual(ref);
    }
  });

  it('send the unit as the API takes it: none for no unit, absent for any', () => {
    expect(unitParam({ name: 'a', metric_type: 'gauge', unit: 'second' })).toBe(
      'second',
    );
    expect(unitParam({ name: 'a', metric_type: 'gauge', unit: null })).toBe(
      'none',
    );
    expect(unitParam({ name: 'a', metric_type: 'gauge' })).toBeUndefined();
  });
});

describe('matchesMetric', () => {
  const listed = {
    name: 'latency',
    metric_type: 'distribution' as const,
    unit: 'millisecond',
  };
  it('matches a metric of any unit by name and type', () => {
    expect(
      matchesMetric({ name: 'latency', metric_type: 'distribution' }, listed),
    ).toBe(true);
  });
  it('tells units apart when the reference has one', () => {
    expect(matchesMetric(listed, listed)).toBe(true);
    expect(matchesMetric({ ...listed, unit: null }, listed)).toBe(false);
    expect(matchesMetric({ ...listed, metric_type: 'gauge' }, listed)).toBe(
      false,
    );
  });
});

describe('the attribute query', () => {
  it('reads key:value pairs, quoted when they hold a space', () => {
    expect(fromQuery('queue:emails  route:"/a b"')).toEqual([
      { key: 'queue', value: 'emails' },
      { key: 'route', value: '/a b' },
    ]);
    expect(fromQuery(undefined)).toEqual([]);
    // What the server would refuse is not shown as a filter.
    expect(fromQuery('queue')).toEqual([]);
  });

  it('writes them back the way the server reads them', () => {
    const pairs = [
      { key: 'queue', value: 'emails' },
      { key: 'route', value: '/a b' },
      { key: 'empty', value: '' },
    ];
    expect(toQuery(pairs)).toBe('queue:emails route:"/a b" empty:""');
    expect(fromQuery(toQuery(pairs))).toEqual(pairs);
    expect(toQuery([])).toBeUndefined();
  });
});

describe('chartRows', () => {
  it('puts every series of a bucket in one row, gaps kept', () => {
    const rows = chartRows({
      interval_seconds: 3600,
      series: [
        {
          aggregate: 'sum',
          group: 'emails',
          points: [
            { bucket: '2026-01-01T00:00:00Z', value: 2 },
            { bucket: '2026-01-01T01:00:00Z', value: null },
          ],
        },
        {
          aggregate: 'sum',
          group: null,
          points: [
            { bucket: '2026-01-01T00:00:00Z', value: 7 },
            { bucket: '2026-01-01T01:00:00Z', value: 1 },
          ],
        },
      ],
    });
    expect(rows.keys).toEqual(['s0', 's1']);
    expect(rows.groups).toEqual(['emails', null]);
    expect(rows.data).toEqual([
      { t: Date.parse('2026-01-01T00:00:00Z'), s0: 2, s1: 7 },
      { t: Date.parse('2026-01-01T01:00:00Z'), s0: null, s1: 1 },
    ]);
  });
});

describe('unitSuffix', () => {
  it('shortens the units Relay keeps', () => {
    expect(unitSuffix('millisecond')).toBe('ms');
    expect(unitSuffix('byte')).toBe('B');
    expect(unitSuffix('percent')).toBe('%');
    expect(unitSuffix(null)).toBe('');
    // Rates and counts carry no unit of the samples.
  });
});

describe('sampleAttributes', () => {
  it('lists its own attributes, not the SDK ones', () => {
    expect(
      sampleAttributes({
        route: { value: '/users', type: 'string' },
        'sentry.environment': { value: 'production', type: 'string' },
        retry: { value: false, type: 'boolean' },
        status: { value: 200, type: 'integer' },
      }),
    ).toBe('retry=false route=/users status=200');
    expect(sampleAttributes({})).toBe('');
  });
});

describe('the search bar', () => {
  const shown = { name: 'jobs', metric_type: 'counter' as const };
  const metrics = [
    shown,
    { name: 'latency', metric_type: 'distribution' as const },
    { name: 'latency', metric_type: 'gauge' as const },
  ];

  it('shows only what was chosen: the defaults are no filter', () => {
    expect(barFilters({}, metrics)).toEqual([]);
    expect(
      barFilters(
        {
          metric: 'counter:jobs',
          agg: 'per_minute',
          group: 'queue',
          q: 'retry:true',
        },
        metrics,
      ),
    ).toEqual([
      { id: 'metric', value: ['jobs'] },
      { id: 'aggregate', value: ['per_minute'] },
      { id: 'group', value: ['queue'] },
      { id: 'retry', value: 'true' },
    ]);
  });

  it('names a metric by its name, with its type only when the name has two', () => {
    expect(barFilters({ metric: 'gauge:latency' }, metrics)).toEqual([
      { id: 'metric', value: ['gauge:latency'] },
    ]);
    expect(
      fromBar([{ id: 'metric', value: ['gauge:latency'] }], shown, metrics),
    ).toEqual({ metric: 'gauge:latency' });
  });

  it('reads several aggregates as one chip, and back', () => {
    expect(barFilters({ agg: 'p50,p99' }, metrics)).toEqual([
      { id: 'aggregate', value: ['p50', 'p99'] },
    ]);
    const latency = {
      name: 'api.latency',
      metric_type: 'distribution' as const,
    };
    expect(
      fromBar([{ id: 'aggregate', value: ['p50', 'p99'] }], latency, [latency]),
    ).toEqual({ agg: 'p50,p99' });
  });

  it('reads the chips back into the address', () => {
    expect(
      fromBar(
        [
          { id: 'metric', value: ['jobs'] },
          { id: 'aggregate', value: ['per_minute'] },
          { id: 'group', value: ['queue'] },
          { id: 'retry', value: 'true' },
        ],
        shown,
        metrics,
      ),
    ).toEqual({
      metric: 'counter:jobs',
      agg: 'per_minute',
      group: 'queue',
      q: 'retry:true',
    });
    // Filtering the default metric keeps it the default.
    expect(fromBar([{ id: 'retry', value: 'true' }], shown, metrics)).toEqual({
      q: 'retry:true',
    });
  });

  it('starts over when the metric changes: its attributes are others', () => {
    expect(
      fromBar(
        [
          { id: 'metric', value: ['distribution:latency'] },
          { id: 'aggregate', value: ['sum'] },
          { id: 'group', value: ['queue'] },
          { id: 'retry', value: 'true' },
        ],
        shown,
        metrics,
      ),
    ).toEqual({ metric: 'distribution:latency' });
  });

  it('a removed chip, or the default chosen, goes back to no chip', () => {
    expect(fromBar([], shown, metrics)).toEqual({});
    // The type's default aggregate is left out of the address.
    expect(
      fromBar([{ id: 'aggregate', value: ['sum'] }], shown, metrics),
    ).toEqual({});
  });
});

describe('the samples tab', () => {
  it('sorts a column largest or newest first, then the other way', () => {
    expect(nextSort('-timestamp', 'value')).toBe('-value');
    expect(nextSort('-value', 'value')).toBe('value');
    expect(nextSort('value', 'value')).toBe('-value');
    expect(nextSort('-value', 'timestamp')).toBe('-timestamp');
    expect(nextSort('-timestamp', 'timestamp')).toBe('timestamp');
  });
});

describe('metricsPage', () => {
  const metric = (
    name: string,
    metric_type: 'counter' | 'gauge',
    count: number,
    at: string,
  ) => ({
    name,
    metric_type,
    unit: null,
    count,
    last_seen: at,
  });
  const metrics = [
    metric('jobs', 'counter', 5, '2026-01-01T02:00:00Z'),
    metric('api.latency', 'gauge', 9, '2026-01-01T01:00:00Z'),
    metric('queue.depth', 'gauge', 1, '2026-01-01T03:00:00Z'),
  ];
  const query = {
    search: '',
    filters: [],
    sorting: [],
    pagination: { pageIndex: 0, pageSize: 2 },
  };

  it('lists by name a page at a time, telling how many there are', () => {
    expect(metricsPage(metrics, query)).toEqual({
      items: [metrics[1], metrics[0]],
      total: 3,
    });
  });

  it('searches the name and filters the type', () => {
    const page = metricsPage(metrics, {
      ...query,
      search: 'E',
      filters: [{ id: 'type', value: ['gauge'] }],
    });
    expect(page.items.map((m) => m.name)).toEqual([
      'api.latency',
      'queue.depth',
    ]);
  });

  it('sorts by samples or last seen, either way', () => {
    const names = (id: string, desc: boolean) =>
      metricsPage(metrics, {
        ...query,
        sorting: [{ id, desc }],
        pagination: { pageIndex: 0, pageSize: 5 },
      }).items.map((m) => m.name);
    expect(names('count', true)).toEqual([
      'api.latency',
      'jobs',
      'queue.depth',
    ]);
    expect(names('last_seen', false)).toEqual([
      'api.latency',
      'jobs',
      'queue.depth',
    ]);
    expect(names('name', true)).toEqual(['queue.depth', 'jobs', 'api.latency']);
  });
});

describe('the overview', () => {
  it('says how far a count moved, or nothing without a window before', () => {
    expect(change(150, 100)).toBe(0.5);
    expect(change(50, 100)).toBe(-0.5);
    expect(change(10, 0)).toBeNull();
  });

  it('ranks the metrics by samples, each with its share, a tie in list order', () => {
    const top = topMetrics(
      [
        { name: 'a', counts: [1, 1] },
        { name: 'b', counts: [5, 1] },
        { name: 'c', counts: [0, 0] },
        { name: 'd', counts: [2, 0] },
      ],
      2,
    );
    expect(top.map((t) => [t.trend.name, t.samples, t.share])).toEqual([
      ['b', 6, 0.6],
      ['a', 2, 0.2],
    ]);
  });
});

import { describe, expect, it } from 'vitest';
import {
  formFromMonitor,
  inputFromForm,
  metricMonitorSchema,
  newMonitorForm,
  WINDOWS,
} from './metric-monitor';

const t = (key: string) => key;

const filled = {
  ...newMonitorForm({ metric: 'distribution:checkout.duration' }),
  name: 'Slow checkout',
  threshold: 500,
};

describe('the monitor form', () => {
  it('offers the windows the server evaluates', () => {
    expect(WINDOWS).toEqual([5, 10, 15, 30, 60, 120, 180, 240, 360, 720, 1440]);
  });

  it('opens on the query it was made from', () => {
    expect(
      newMonitorForm({
        metric: 'distribution:checkout.duration',
        agg: 'p50',
        q: 'route:/pay',
        environment: 'production',
      }),
    ).toEqual({
      name: '',
      metric: 'distribution:checkout.duration',
      aggregate: 'p50',
      query: 'route:/pay',
      environment: 'production',
      comparison: 'above',
      threshold: Number.NaN,
      window_minutes: 5,
    });
    // With no aggregate, the metric type's default.
    expect(newMonitorForm({ metric: 'counter:jobs' }).aggregate).toBe('sum');
    expect(newMonitorForm({}).metric).toBe('');
  });

  it('needs a name, a metric, an aggregate the type has and a number', () => {
    const schema = metricMonitorSchema(t);
    expect(schema.safeParse(filled).success).toBe(true);
    for (const broken of [
      { name: ' ' },
      { metric: '' },
      { aggregate: 'p95', metric: 'gauge:queue.depth' },
      { threshold: Number.NaN },
      { query: 'queue' },
    ]) {
      expect(
        schema.safeParse({ ...filled, ...broken }).success,
        JSON.stringify(broken),
      ).toBe(false);
    }
  });

  it('sends the query and the rule as the API takes them', () => {
    expect(
      inputFromForm({
        ...filled,
        name: ' Slow checkout ',
        query: 'route:/pay',
        environment: '',
      }),
    ).toEqual({
      name: 'Slow checkout',
      metric_name: 'checkout.duration',
      metric_type: 'distribution',
      metric_unit: null,
      aggregate: 'p95',
      query: 'route:/pay',
      environment: null,
      window_minutes: 5,
      comparison: 'above',
      threshold: 500,
    });
  });

  it('opens an existing monitor whole', () => {
    expect(
      formFromMonitor({
        name: 'Slow',
        metric_name: 'checkout.duration',
        metric_type: 'distribution',
        metric_unit: null,
        aggregate: 'p95',
        query: null,
        environment: 'production',
        comparison: 'below',
        threshold: 3,
        window_minutes: 15,
      }),
    ).toEqual({
      name: 'Slow',
      metric: 'distribution:checkout.duration',
      aggregate: 'p95',
      query: '',
      environment: 'production',
      comparison: 'below',
      threshold: 3,
      window_minutes: 15,
    });
  });

  it('keeps the metric unit both ways: none for no unit, null for any', () => {
    for (const [metric_unit, metric] of [
      ['millisecond', 'distribution:checkout.duration:millisecond'],
      ['none', 'distribution:checkout.duration:none'],
      [null, 'distribution:checkout.duration'],
    ] as const) {
      const form = formFromMonitor({
        name: 'Slow',
        metric_name: 'checkout.duration',
        metric_type: 'distribution',
        metric_unit,
        aggregate: 'p95',
        query: null,
        environment: null,
        comparison: 'above',
        threshold: 3,
        window_minutes: 5,
      });
      expect(form.metric).toBe(metric);
      expect(inputFromForm(form).metric_unit).toBe(metric_unit);
    }
  });
});

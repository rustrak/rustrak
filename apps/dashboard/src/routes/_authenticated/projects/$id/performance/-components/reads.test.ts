import { describe, expect, it } from 'vitest';
import {
  environmentOf,
  isEndpointListAddress,
  scopeChange,
  switchView,
  validatePerformanceSearch,
  viewOf,
  withEnvironment,
} from './reads';

describe('validatePerformanceSearch', () => {
  it('keeps what each tab reads and drops what none does', () => {
    expect(
      validatePerformanceSearch({
        view: 'queries',
        sort: '-mean',
        kind: 'background',
        period: '7d',
      }),
    ).toEqual({
      view: 'queries',
      sort: '-mean',
      kind: 'background',
      period: '7d',
      q: undefined,
      page: undefined,
      per: undefined,
    });
    // `count` sorts endpoints, not queries; `nightly` is no kind.
    const search = validatePerformanceSearch({
      view: 'queries',
      sort: '-count',
      kind: 'nightly',
    });
    expect(search.sort).toBeUndefined();
    expect(search.kind).toBeUndefined();
  });
});

describe('switchView', () => {
  it('keeps the window and the environment, and drops the tab of its own', () => {
    const endpoints = validatePerformanceSearch({
      view: 'endpoints',
      q: 'environment:production checkout',
      sort: '-count',
      page: 3,
      period: '7d',
    });
    const queries = switchView(endpoints, 'queries');
    expect(queries.view).toBe('queries');
    expect(queries.period).toBe('7d');
    expect(queries.sort).toBeUndefined();
    expect(queries.page).toBeUndefined();
    expect(environmentOf(queries)).toBe('production');
    expect(queries.q).not.toContain('checkout');
    expect(switchView(queries, 'overview').view).toBeUndefined();
  });

  it('keeps every environment the bar names', () => {
    const endpoints = validatePerformanceSearch({
      view: 'endpoints',
      q: 'environment:production,staging',
    });
    const queries = switchView(endpoints, 'queries');
    expect(queries.q).toBe('environment:production,staging');
    expect(environmentOf(queries)).toBe('production,staging');
  });

  it('keeps the kind on the overview only, the one tab that reads it', () => {
    const overview = validatePerformanceSearch({ kind: 'background' });
    expect(switchView(overview, 'endpoints').kind).toBeUndefined();
    const back = validatePerformanceSearch({ kind: 'web', view: 'queries' });
    expect(switchView(back, 'overview').kind).toBe('web');
  });
});

describe('scopeChange', () => {
  it('changes one control and writes no default', () => {
    const search = validatePerformanceSearch({ period: '7d', kind: 'web' });
    expect(scopeChange(search, { kind: undefined }).kind).toBeUndefined();
    expect(scopeChange(search, { period: '14d' }).period).toBeUndefined();
    const staging = scopeChange(search, { environment: 'staging' });
    expect(environmentOf(staging)).toBe('staging');
    expect(staging.kind).toBe('web');
  });
});

describe('withEnvironment', () => {
  it('sets or clears the one environment, back on the first page', () => {
    const search = validatePerformanceSearch({ view: 'endpoints', page: 2 });
    const set = withEnvironment(search, 'staging');
    expect(environmentOf(set)).toBe('staging');
    expect(set.page).toBeUndefined();
    expect(environmentOf(withEnvironment(set, undefined))).toBeUndefined();
  });
});

describe('isEndpointListAddress', () => {
  it('sends a list address with no tab to the list', () => {
    expect(isEndpointListAddress({ sort: '-count' })).toBe(true);
    expect(isEndpointListAddress({ page: 2 })).toBe(true);
    expect(isEndpointListAddress({ q: 'checkout' })).toBe(true);
  });

  it('leaves the overview, and its environment, where they are', () => {
    expect(isEndpointListAddress({})).toBe(false);
    expect(isEndpointListAddress({ q: 'environment:production' })).toBe(false);
    expect(isEndpointListAddress({ view: 'endpoints', sort: '-count' })).toBe(
      false,
    );
  });
});

describe('viewOf', () => {
  it('opens an address made for the endpoint list on the list', () => {
    // The loader starts the open tab's reads: the list's, not the overview's.
    expect(viewOf({ sort: '-count' })).toBe('endpoints');
    expect(viewOf({})).toBe('overview');
    expect(viewOf({ view: 'queries', sort: '-mean' })).toBe('queries');
  });
});

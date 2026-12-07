import { describe, expect, it } from 'vitest';
import {
  apiPeriod,
  createPeriodStore,
  metricsPeriod,
  performancePeriod,
  periodChoice,
  periodHours,
} from './period';

describe('period', () => {
  it('reads hours and days', () => {
    expect(periodHours('24h')).toBe(24);
    expect(periodHours('7d')).toBe(168);
  });

  it('sends all time as no period', () => {
    expect(apiPeriod('all')).toBeUndefined();
    expect(apiPeriod('7d')).toBe('7d');
  });
});

describe('performancePeriod', () => {
  it('reads the windows the performance pages offer', () => {
    expect(performancePeriod('24h')).toBe('24h');
    expect(performancePeriod('90d')).toBe('90d');
  });

  it('reads all time, from an older address or saved view, as the widest', () => {
    expect(performancePeriod('all')).toBe('90d');
  });

  it('leaves anything else to the default', () => {
    expect(performancePeriod(undefined)).toBeUndefined();
    expect(performancePeriod('365d')).toBeUndefined();
  });
});

describe('metricsPeriod', () => {
  it('adds the last hour and the last six to the performance windows', () => {
    expect(metricsPeriod('1h')).toBe('1h');
    expect(metricsPeriod('6h')).toBe('6h');
    expect(metricsPeriod('90d')).toBe('90d');
    expect(metricsPeriod('all')).toBe('90d');
    expect(metricsPeriod('2h')).toBeUndefined();
  });
});

/** A storage that keeps its items in a `Map` (the suite runs in Node). */
function memoryStorage() {
  const items = new Map<string, string>();
  return {
    getItem: (key: string) => items.get(key) ?? null,
    setItem: (key: string, value: string) => {
      items.set(key, value);
    },
  };
}

describe('periodChoice', () => {
  it('reads the windows the pages with all time offer', () => {
    expect(periodChoice('all')).toBe('all');
    expect(periodChoice('90d')).toBeUndefined();
  });
});

describe('createPeriodStore', () => {
  it('opens every page, of every project, on the window last picked', () => {
    const storage = memoryStorage();
    const store = createPeriodStore(() => storage);

    expect(store.read(performancePeriod)).toBe('14d');
    store.remember('7d');
    store.refresh();
    expect(store.read(performancePeriod)).toBe('7d');
    expect(store.read(metricsPeriod)).toBe('7d');
    expect(store.read(periodChoice)).toBe('7d');
  });

  it('keeps the page on its window until the reader moves to another page', () => {
    const storage = memoryStorage();
    const store = createPeriodStore(() => storage);
    expect(store.read(periodChoice)).toBe('14d');

    // The pick's own address carries it; a render of the page as it was, or
    // a pick in another tab, leaves this page where it is.
    store.remember('7d');
    storage.setItem('rustrak:period', '30d');
    expect(store.read(periodChoice)).toBe('14d');

    store.refresh();
    expect(store.read(periodChoice)).toBe('30d');
  });

  it('falls back to the default where the page does not offer the window', () => {
    const storage = memoryStorage();
    const store = createPeriodStore(() => storage);

    store.remember('1h');
    store.refresh();
    expect(store.read(performancePeriod)).toBe('14d');
    expect(store.read(metricsPeriod)).toBe('1h');
  });

  it('opens on the default where the browser refuses storage', () => {
    const store = createPeriodStore(() => {
      throw new DOMException('The operation is insecure.', 'SecurityError');
    });

    expect(() => store.remember('7d')).not.toThrow();
    expect(store.read(performancePeriod)).toBe('14d');
  });
});

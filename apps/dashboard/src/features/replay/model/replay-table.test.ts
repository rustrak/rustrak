import type { DataTableQuery } from '@rustrak/ui';
import { describe, expect, it } from 'vitest';
import { replayListParams, withServerQuery } from './replay-table';

const base: DataTableQuery = {
  sorting: [],
  filters: [],
  search: '',
  pagination: { pageIndex: 0, pageSize: 25 },
};

describe('replayListParams', () => {
  it('asks for the first page and leaves the order to the API', () => {
    expect(replayListParams(base)).toEqual({ page: 1, per_page: 25 });
  });

  it('sends every filter in the shape the API reads', () => {
    expect(
      replayListParams({
        search: 'ana@',
        filters: [
          { id: 'has', value: ['errors', 'rage_clicks'] },
          { id: 'os', value: ['Android'] },
          { id: 'release', value: ['shop@1', 'shop@2'] },
          { id: 'duration', value: [30, null] },
          { id: 'errors', value: [null, 5] },
          { id: 'dead', value: [1, 2] },
          { id: 'rage', value: [0, 0] },
        ],
        sorting: [{ id: 'duration', desc: true }],
        pagination: { pageIndex: 2, pageSize: 50 },
      }),
    ).toEqual({
      page: 3,
      per_page: 50,
      query: 'ana@',
      has: 'errors,rage_clicks',
      os: 'Android',
      release: 'shop@1,shop@2',
      duration_min: 30,
      errors_max: 5,
      dead_clicks_min: 1,
      dead_clicks_max: 2,
      rage_clicks_min: 0,
      rage_clicks_max: 0,
      sort: 'duration',
      order: 'desc',
    });
  });

  it('sorts by the column it was asked to, either way', () => {
    const sorted = (id: string, desc: boolean) =>
      replayListParams({ ...base, sorting: [{ id, desc }] });
    expect(sorted('replay', false)).toMatchObject({
      sort: 'started_at',
      order: 'asc',
    });
    expect(sorted('dead', true)).toMatchObject({
      sort: 'count_dead_clicks',
      order: 'desc',
    });
  });
});

describe('withServerQuery', () => {
  it('drops a sort the API does not know', () => {
    const known = { id: 'activity', desc: true };
    const sorting = [{ id: 'toString', desc: true }, known];
    expect(withServerQuery({ ...base, sorting }).sorting).toEqual([known]);
  });

  const filtered = (id: string, value: unknown) =>
    withServerQuery({ ...base, filters: [{ id, value }] }).filters;

  it('rounds a range to the whole numbers inside it', () => {
    expect(filtered('errors', [1.5, 3.5])).toEqual([
      { id: 'errors', value: [2, 3] },
    ]);
    expect(filtered('duration', [0, null])).toEqual([
      { id: 'duration', value: [0, null] },
    ]);
    expect(filtered('rage', [Number.POSITIVE_INFINITY, null])).toEqual([]);
  });

  it('keeps only what `has` can ask for', () => {
    expect(filtered('has', ['rage_clicks', 'bogus'])).toEqual([
      { id: 'has', value: ['rage_clicks'] },
    ]);
    expect(filtered('has', ['bogus'])).toEqual([]);
    expect(filtered('os', ['Android'])).toEqual([
      { id: 'os', value: ['Android'] },
    ]);
  });
});

/**
 * Reads for the transaction feature: endpoints and their samples, the
 * project's performance overview and its database statements.
 */
import type {
  PerformanceGetBreakdownData,
  PerformanceGetOverviewData,
  PerformanceGetQueryData,
  PerformanceListQueriesData,
  SlowQueryDetail,
  TransactionStatsResponse,
  TransactionsGetStatGroupData,
  TransactionsGetStatGroupTimeseriesData,
  TransactionsGetStatsData,
  TransactionsListData,
} from '@rustrak/client';
import { queryOptions } from '@tanstack/react-query';
import { projectScope } from '@/shared/api/keys';
import { ApiError, orThrow } from '@/shared/api/query';
import { api } from '@/shared/api/rustrak';

type TransactionsListQuery = NonNullable<TransactionsListData['query']>;
type TransactionStatsQuery = NonNullable<TransactionsGetStatsData['query']>;
type StatGroupQuery = TransactionsGetStatGroupData['query'];
type StatGroupTrendQuery = TransactionsGetStatGroupTimeseriesData['query'];
type OverviewQuery = NonNullable<PerformanceGetOverviewData['query']>;
type BreakdownQuery = NonNullable<PerformanceGetBreakdownData['query']>;
type SlowQueriesQuery = NonNullable<PerformanceListQueriesData['query']>;
type SlowQueryQuery = NonNullable<PerformanceGetQueryData['query']>;

export const transactionQueries = {
  all: (projectId: number) =>
    [...projectScope(projectId), 'transactions'] as const,
  list: (projectId: number, query: TransactionsListQuery = {}) =>
    queryOptions({
      queryKey: [...transactionQueries.all(projectId), 'list', query],
      queryFn: ({ signal }) =>
        orThrow(
          api().transactions.list({
            path: { project_id: projectId },
            query,
            signal,
          }),
        ),
    }),
  detail: (projectId: number, transactionId: string) =>
    queryOptions({
      queryKey: [...transactionQueries.all(projectId), 'detail', transactionId],
      queryFn: ({ signal }) =>
        orThrow(
          api().transactions.get({
            path: { project_id: projectId, transaction_id: transactionId },
            signal,
          }),
        ),
    }),
  stats: (projectId: number, query: TransactionStatsQuery = {}) =>
    queryOptions({
      queryKey: [...transactionQueries.all(projectId), 'stats', query],
      queryFn: ({ signal }) =>
        orThrow(
          api().transactions.getStats({
            path: { project_id: projectId },
            query,
            signal,
          }),
        ),
    }),
  /**
   * Aggregate metrics for one transaction group, or `null` when the group has
   * never been sampled.
   *
   * `not_found` is how the server says "no rows under this name", a real empty
   * answer. Every other failure stays a failure: swallowing `network` and
   * `server_error` too would render an outage as "this endpoint has no
   * metrics".
   */
  group: (projectId: number, query: StatGroupQuery) =>
    queryOptions({
      queryKey: [...transactionQueries.all(projectId), 'group', query],
      queryFn: async ({ signal }): Promise<TransactionStatsResponse | null> => {
        try {
          return await orThrow(
            api().transactions.getStatGroup({
              path: { project_id: projectId },
              query,
              signal,
            }),
          );
        } catch (error) {
          if (error instanceof ApiError && error.error.kind === 'not_found') {
            return null;
          }
          throw error;
        }
      },
    }),
  /** One endpoint's runs, failures, p50 and p95 per bucket over the window. */
  groupTrend: (projectId: number, query: StatGroupTrendQuery) =>
    queryOptions({
      queryKey: [...transactionQueries.all(projectId), 'group-trend', query],
      queryFn: ({ signal }) =>
        orThrow(
          api().transactions.getStatGroupTimeseries({
            path: { project_id: projectId },
            query,
            signal,
          }),
        ),
    }),
  /** The window's figures, the previous window's, and the trend. */
  overview: (projectId: number, query: OverviewQuery) =>
    queryOptions({
      queryKey: [...transactionQueries.all(projectId), 'overview', query],
      queryFn: ({ signal }) =>
        orThrow(
          api().performance.getOverview({
            path: { project_id: projectId },
            query,
            signal,
          }),
        ),
    }),
  /** Where the transactions' time goes, by category. */
  breakdown: (projectId: number, query: BreakdownQuery) =>
    queryOptions({
      queryKey: [...transactionQueries.all(projectId), 'breakdown', query],
      queryFn: ({ signal }) =>
        orThrow(
          api().performance.getBreakdown({
            path: { project_id: projectId },
            query,
            signal,
          }),
        ),
    }),
  /** Database statements by shape. */
  slowQueries: (projectId: number, query: SlowQueriesQuery) =>
    queryOptions({
      queryKey: [...transactionQueries.all(projectId), 'queries', query],
      queryFn: ({ signal }) =>
        orThrow(
          api().performance.listQueries({
            path: { project_id: projectId },
            query,
            signal,
          }),
        ),
    }),
  /**
   * One statement shape: figures, trend, where it runs, slowest calls; `null`
   * when it did not run in the window, which `not_found` says (as `group`).
   */
  slowQuery: (projectId: number, queryId: string, query: SlowQueryQuery) =>
    queryOptions({
      queryKey: [...transactionQueries.all(projectId), 'query', queryId, query],
      queryFn: async ({ signal }): Promise<SlowQueryDetail | null> => {
        try {
          return await orThrow(
            api().performance.getQuery({
              path: { project_id: projectId, query_id: queryId },
              query,
              signal,
            }),
          );
        } catch (error) {
          if (error instanceof ApiError && error.error.kind === 'not_found') {
            return null;
          }
          throw error;
        }
      },
    }),
};

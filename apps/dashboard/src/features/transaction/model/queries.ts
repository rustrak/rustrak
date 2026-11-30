/** One query's page, keeping the window and environment it was read in. */
export function queryHref(
  projectId: number,
  group: string,
  scope: { period?: string; environment?: string } = {},
): string {
  const params = new URLSearchParams();
  if (scope.period) params.set('period', scope.period);
  if (scope.environment) params.set('environment', scope.environment);
  const query = params.size ? `?${params}` : '';
  return `/projects/${projectId}/performance/queries/${group}${query}`;
}

/** `?view=` as typed search: the overview is the default, so it stays out. */
export function viewParam(value: unknown): 'queries' | undefined {
  return value === 'queries' ? value : undefined;
}

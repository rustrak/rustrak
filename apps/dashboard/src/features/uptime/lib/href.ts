export function uptimeListHref(projectId: number): string {
  return `/projects/${projectId}/uptime`;
}

export function newUptimeHref(projectId: number): string {
  return `${uptimeListHref(projectId)}/new`;
}

export function uptimeHref(projectId: number, id: string): string {
  return `${uptimeListHref(projectId)}/m/${id}`;
}

export function editUptimeHref(projectId: number, id: string): string {
  return `${uptimeHref(projectId, id)}/edit`;
}

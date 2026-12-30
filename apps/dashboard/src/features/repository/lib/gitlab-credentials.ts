import type { UpdateGitLab } from '@rustrak/client';

/** An add must never rotate an existing signing key by accident. */
export function credentialChange(
  edit: 'add' | 'token' | number,
  credential: string,
  projectId: number,
  existing: readonly number[],
): Omit<UpdateGitLab, 'version'> | 'duplicate' | null {
  const value = credential.trim();
  if (!value) return null;
  if (edit === 'token') return { access_token: value };
  if (edit === 'add' && existing.includes(projectId)) return 'duplicate';
  return {
    projects: [
      { project_id: edit === 'add' ? projectId : edit, signing_token: value },
    ],
  };
}

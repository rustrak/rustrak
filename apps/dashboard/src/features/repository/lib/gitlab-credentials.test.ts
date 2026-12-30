import { describe, expect, it } from 'vitest';
import { credentialChange } from './gitlab-credentials';

describe('GitLab credential edits', () => {
  it('leaves blank credentials unchanged', () => {
    expect(credentialChange('token', ' ', 0, [42])).toBeNull();
    expect(credentialChange(42, '', 0, [42])).toBeNull();
  });
  it('never treats an existing project as an addition', () => {
    expect(credentialChange('add', 'fixture', 42, [42])).toBe('duplicate');
    expect(credentialChange('add', 'fixture', 43, [42])).toEqual({
      projects: [{ project_id: 43, signing_token: 'fixture' }],
    });
  });
  it('uses the selected project on rotation and sends only the new credential', () => {
    expect(credentialChange(42, 'fixture', 43, [42, 43])).toEqual({
      projects: [{ project_id: 42, signing_token: 'fixture' }],
    });
    expect(credentialChange('token', ' fixture ', 43, [42])).toEqual({
      access_token: 'fixture',
    });
  });
});

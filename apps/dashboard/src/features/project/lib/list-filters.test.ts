import { describe, expect, it } from 'vitest';
import { projectListFilters } from './list-filters';

describe('projectListFilters', () => {
  it('asks for nothing when no filter is set', () => {
    expect(projectListFilters({})).toEqual({});
  });

  it('reads a period alone as the projects active in it', () => {
    expect(projectListFilters({ period: '7d' })).toEqual({
      activity: 'active',
      activity_period: '7d',
    });
  });

  it('reads a status alone over the last day', () => {
    expect(projectListFilters({ status: 'inactive' })).toEqual({
      activity: 'inactive',
      activity_period: '24h',
    });
  });

  it('sends every platform of the picked types, once each', () => {
    const { platform } = projectListFilters({ type: 'mobile,mobile' });
    const platforms = platform?.split(',') ?? [];
    expect(platforms).toContain('android');
    expect(platforms).toContain('flutter');
    // What the Cocoa SDK reports, so auto-detected iOS projects.
    expect(platforms).toContain('cocoa');
    expect(platforms).not.toContain('python');
    expect(new Set(platforms).size).toBe(platforms.length);

    const both = projectListFilters({ type: 'mobile,server' }).platform;
    expect(both?.split(',')).toContain('python');
  });
});

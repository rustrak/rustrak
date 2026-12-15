import { describe, expect, it } from 'vitest';
import { cooldownUnit, defaultCooldown, newAlertHref } from './rule-summary';

describe('cooldownUnit', () => {
  it('reads minutes in the largest whole unit', () => {
    expect(cooldownUnit(0)).toBeNull();
    expect(cooldownUnit(5)).toEqual({ unit: 'minute', value: 5 });
    expect(cooldownUnit(60)).toEqual({ unit: 'hour', value: 1 });
    expect(cooldownUnit(90)).toEqual({ unit: 'minute', value: 90 });
    expect(cooldownUnit(2880)).toEqual({ unit: 'day', value: 2 });
  });
});

describe('defaultCooldown', () => {
  it('starts an every-event rule at every time, the rest at an hour', () => {
    expect(defaultCooldown('new_event')).toBe(0);
    expect(defaultCooldown('new_issue')).toBe(60);
  });
});

describe('newAlertHref', () => {
  it('carries the trigger and the issue type the form starts on', () => {
    expect(newAlertHref(7)).toBe('/projects/7/alerts/new');
    expect(newAlertHref(7, 'resolved')).toBe(
      '/projects/7/alerts/new?type=resolved',
    );
    expect(newAlertHref(7, 'new_issue', 'uptime_domain_failure')).toBe(
      '/projects/7/alerts/new?type=new_issue&issueType=uptime_domain_failure',
    );
  });
});

import { describe, expect, it } from 'vitest';
import {
  conditionsFromForm,
  environmentsOf,
  formFromConditions,
} from './rule-conditions';

describe('conditionsFromForm', () => {
  it('saves no level or issue type for feedback, which has neither to filter on', () => {
    // A rule switched from new issues to feedback keeps the level it had in
    // the form, hidden; saved, it would reject feedback at its default `info`.
    expect(
      conditionsFromForm({
        alert_types: ['new_feedback'],
        min_level: 'error',
        environments: '',
        min_events: 1,
        issue_type: 'error',
        issue_type_include: true,
      }),
    ).toEqual({});
  });

  it('saves what any of several triggers can be filtered on', () => {
    const filled = {
      min_level: 'error' as const,
      environments: '',
      min_events: 10,
      issue_type: 'error' as const,
      issue_type_include: true,
    };
    const issue_type = { include: true, value: 'error' };
    expect(
      conditionsFromForm({ alert_types: ['resolved', 'new_issue'], ...filled }),
    ).toEqual({ min_level: 'error', min_events: 10, issue_type });
    expect(
      conditionsFromForm({
        alert_types: ['new_feedback', 'resolved'],
        ...filled,
      }),
    ).toEqual({ issue_type });
  });

  it('saves no level for a resolved rule, which would never fire with one', () => {
    expect(
      conditionsFromForm({
        alert_types: ['resolved'],
        min_level: 'error',
        environments: '',
        min_events: 1,
        issue_type: 'uptime_domain_failure',
        issue_type_include: true,
      }),
    ).toEqual({
      issue_type: { include: true, value: 'uptime_domain_failure' },
    });
  });

  it('keeps every filter but the event count for a new-event rule', () => {
    // Every event fires it, so "once it reaches N events" means nothing.
    expect(
      conditionsFromForm({
        alert_types: ['new_event'],
        min_level: 'error',
        environments: 'production',
        min_events: 5,
        issue_type: 'error',
        issue_type_include: true,
      }),
    ).toEqual({
      min_level: 'error',
      environments: ['production'],
      issue_type: { include: true, value: 'error' },
    });
  });

  it('sends nothing for filters left at their defaults', () => {
    expect(
      conditionsFromForm({
        alert_types: ['new_issue'],
        min_level: 'any',
        environments: ' ',
        min_events: 1,
        issue_type: 'any',
        issue_type_include: true,
      }),
    ).toEqual({});
  });

  it('splits environments and keeps the count only for new issues', () => {
    const filled = {
      min_level: 'error',
      environments: 'production, staging,,',
      min_events: 10,
      issue_type: 'any',
      issue_type_include: true,
    } as const;
    expect(
      conditionsFromForm({ alert_types: ['new_issue'], ...filled }),
    ).toEqual({
      min_level: 'error',
      environments: ['production', 'staging'],
      min_events: 10,
    });
    expect(
      conditionsFromForm({ alert_types: ['regression'], ...filled }),
    ).toEqual({ min_level: 'error', environments: ['production', 'staging'] });
  });

  it('saves the issue type as Sentry does, equal or not equal to it', () => {
    const base = {
      alert_types: ['new_issue'],
      min_level: 'any',
      environments: '',
      min_events: 1,
    } as const;
    expect(
      conditionsFromForm({
        ...base,
        issue_type: 'uptime_domain_failure',
        issue_type_include: true,
      }),
    ).toEqual({
      issue_type: { include: true, value: 'uptime_domain_failure' },
    });
    expect(
      conditionsFromForm({
        ...base,
        issue_type: 'uptime_domain_failure',
        issue_type_include: false,
      }),
    ).toEqual({
      issue_type: { include: false, value: 'uptime_domain_failure' },
    });
    expect(
      conditionsFromForm({
        ...base,
        issue_type: 'any',
        issue_type_include: false,
      }),
    ).toEqual({});
  });

  it('keeps a picked environment whole, commas and all', () => {
    // The alert editor picks names rather than typing a line; a name with a
    // comma is one environment, not two.
    expect(
      conditionsFromForm({
        alert_types: ['regression'],
        min_level: 'any',
        environments: ['eu,west', ' prod '],
        min_events: 1,
        issue_type: 'any',
        issue_type_include: true,
      }),
    ).toEqual({ environments: ['eu,west', 'prod'] });
  });
});

describe('environmentsOf', () => {
  it('reads the stored list, or none', () => {
    expect(environmentsOf({ environments: ['eu,west'] })).toEqual(['eu,west']);
    expect(environmentsOf({})).toEqual([]);
  });
});

describe('formFromConditions', () => {
  it('reads stored conditions back into the form', () => {
    expect(
      formFromConditions({
        min_level: 'warning',
        environments: ['production'],
        min_events: 5,
        issue_type: { include: false, value: 'uptime_domain_failure' },
      }),
    ).toEqual({
      min_level: 'warning',
      environments: 'production',
      min_events: 5,
      issue_type: 'uptime_domain_failure',
      issue_type_include: false,
    });
    expect(formFromConditions({})).toEqual({
      min_level: 'any',
      environments: '',
      min_events: 1,
      issue_type: 'any',
      issue_type_include: true,
    });
  });
});

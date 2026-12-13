import { describe, expect, it } from 'vitest';
import {
  escalatingMessage,
  regressionMessage,
  resolutionOf,
  resolvedByAgeMessage,
  resolvedInReleaseMessage,
} from './resolution';

describe('resolutionOf', () => {
  it('reads a known release', () => {
    expect(
      resolutionOf({
        status: 'resolved',
        status_details: { inRelease: 'app@1.0.4120' },
      }),
    ).toEqual({ kind: 'release', version: 'app@1.0.4120' });
  });

  it('reads the next release while it is not known', () => {
    expect(
      resolutionOf({
        status: 'resolved',
        status_details: { inNextRelease: true },
      }),
    ).toEqual({ kind: 'nextRelease' });
  });

  it('has none for a plain resolve or another status', () => {
    expect(resolutionOf({ status: 'resolved', status_details: {} })).toBeNull();
    expect(
      resolutionOf({
        status: 'unresolved',
        status_details: { inRelease: 'stale' },
      }),
    ).toBeNull();
  });
});

describe('resolvedInReleaseMessage', () => {
  it('says above the current release under semver', () => {
    expect(
      resolvedInReleaseMessage({
        version: '',
        current_release_version: 'app@1.0.4118',
      }),
    ).toEqual({
      key: 'activity.resolvedAfterRelease',
      values: { version: 'app@1.0.4118' },
    });
  });

  it('names a known release', () => {
    expect(resolvedInReleaseMessage({ version: 'b' })).toEqual({
      key: 'activity.resolvedInRelease',
      values: { version: 'b' },
    });
  });

  it('says the upcoming release while none is known', () => {
    expect(resolvedInReleaseMessage({ version: '' })).toEqual({
      key: 'activity.resolvedInNextRelease',
    });
  });
});

describe('regressionMessage', () => {
  it('names the release the event came from', () => {
    expect(regressionMessage({ version: '1.0.4120' })).toEqual({
      key: 'activity.regressionInRelease',
      values: { version: '1.0.4120' },
    });
  });

  it('falls back without one', () => {
    expect(regressionMessage({ status: 'unresolved' })).toEqual({
      key: 'activity.regression',
    });
  });
});

describe('resolvedByAgeMessage', () => {
  it('says how long the issue went unseen, in days when whole', () => {
    expect(resolvedByAgeMessage({ age: 168 })).toEqual({
      key: 'activity.resolvedByAgeDays',
      values: { count: 7 },
    });
    expect(resolvedByAgeMessage({ age: 6 })).toEqual({
      key: 'activity.resolvedByAgeHours',
      values: { count: 6 },
    });
  });

  it('falls back to inactivity alone without a usable age', () => {
    expect(resolvedByAgeMessage({})).toEqual({
      key: 'activity.resolvedByAge',
    });
  });
});

describe('escalatingMessage', () => {
  it('names the forecast it went over', () => {
    expect(escalatingMessage({ forecast: 20 })).toEqual({
      key: 'activity.escalating',
      values: { forecast: 20 },
    });
  });

  it('names the count of a snooze that ran out', () => {
    expect(
      escalatingMessage({ expired_snooze: { count: 10, window: null } }),
    ).toEqual({ key: 'activity.escalatingAfterEvents', values: { count: 10 } });
  });

  it('names the count and its window', () => {
    expect(
      escalatingMessage({ expired_snooze: { count: 5, window: 1440 } }),
    ).toEqual({
      key: 'activity.escalatingAfterEventsWithin',
      values: { count: 5, amount: 1, unit: 'days' },
    });
  });

  it('names the users and their window', () => {
    expect(
      escalatingMessage({ expired_snooze: { user_count: 3, user_window: 60 } }),
    ).toEqual({
      key: 'activity.escalatingAfterUsersWithin',
      values: { count: 3, amount: 1, unit: 'hours' },
    });
    expect(escalatingMessage({ expired_snooze: { user_count: 3 } })).toEqual({
      key: 'activity.escalatingAfterUsers',
      values: { count: 3 },
    });
  });

  it('says only that it escalated when it knows no more', () => {
    expect(escalatingMessage({})).toEqual({
      key: 'activity.escalatingFlagged',
    });
  });
});

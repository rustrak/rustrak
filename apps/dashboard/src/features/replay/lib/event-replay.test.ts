import { describe, expect, it } from 'vitest';
import { replayIdOf } from './event-replay';

describe('replayIdOf', () => {
  it('reads the replay an error was sent from', () => {
    expect(
      replayIdOf({ contexts: { replay: { replay_id: 'd3c01af72a85' } } }),
    ).toBe('d3c01af72a85');
  });

  it('falls back on the tag the browser SDK sets', () => {
    expect(replayIdOf({ tags: [['replayId', 'abc']] })).toBe('abc');
    expect(replayIdOf({ tags: { replayId: 'abc' } })).toBe('abc');
  });

  it('answers nothing for an event sent outside a replay', () => {
    expect(replayIdOf({ contexts: { os: {} } })).toBeUndefined();
  });
});

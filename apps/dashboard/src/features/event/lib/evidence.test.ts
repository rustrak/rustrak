import { describe, expect, it } from 'vitest';
import { readEvidence } from './evidence';

const rageClick = (evidence: unknown) => ({
  occurrence: { type: 'replay_click_rage', evidence },
});

describe('readEvidence', () => {
  it('reads what a rage click was on, component first', () => {
    expect(
      readEvidence(
        rageClick({
          selector: 'button#pay',
          clicked_element: 'button#pay.btn',
          component_name: 'PayButton',
        }),
      ),
    ).toEqual([
      ['component_name', 'PayButton'],
      ['clicked_element', 'button#pay.btn'],
      ['selector', 'button#pay'],
    ]);
  });

  it('leaves out what is missing or is not text', () => {
    expect(
      readEvidence(rageClick({ selector: 'a', clicked_element: 3 })),
    ).toEqual([['selector', 'a']]);
  });

  it('finds none in any other event', () => {
    expect(readEvidence({})).toEqual([]);
    expect(readEvidence({ occurrence: 'x' })).toEqual([]);
    expect(
      readEvidence({ occurrence: { type: 'n_plus_one_db', evidence: {} } }),
    ).toEqual([]);
  });
});

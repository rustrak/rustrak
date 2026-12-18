import { describe, expect, it } from 'vitest';
import { playableCss } from './css';

describe('playableCss', () => {
  it('turns the states only a live pointer or focus gives into attributes the player sets', () => {
    expect(
      playableCss('a:hover>b:focus{} i:focus-within:focus-visible{}'),
    ).toBe(
      'a[data-replay-hover]>b[data-replay-focus]{} i[data-replay-focus-within][data-replay-focus-visible]{}',
    );
  });

  it('leaves an escaped class name and a hover media query alone', () => {
    const css =
      '@media (hover:hover){.hover\\:x[data-a]{}} @media (any-hover: hover){.focus\\:y{}}';
    expect(playableCss(css)).toBe(css);
    expect(playableCss('.hover\\:x:hover{}')).toBe(
      '.hover\\:x[data-replay-hover]{}',
    );
  });

  it('asks the size of the recorded window, not of the screen it is watched on', () => {
    expect(playableCss('@media (max-device-width: 600px){}')).toBe(
      '@media (max-width: 600px){}',
    );
    expect(playableCss('.max-device-width{}')).toBe('.max-device-width{}');
  });

  it('leaves strings, addresses, comments and escapes as they were', () => {
    const css = [
      '[title=":hover"]{content:"\\":focus"}',
      "i::after{content:'it is :hover'}",
      'b{background:url(/icon:hover.svg)}',
      "b{background:url(it\\'s:hover.svg)}",
      "/* don't touch a:hover */",
    ].join('');
    expect(playableCss(css)).toBe(css);
    expect(playableCss(`${css}a:hover{}`)).toBe(`${css}a[data-replay-hover]{}`);
  });
});

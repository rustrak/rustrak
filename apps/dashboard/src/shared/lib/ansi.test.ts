import { describe, expect, it } from 'vitest';
import { ansiCss, ansiSpans, stripAnsi } from './ansi';

/** The tokens a run was coloured with, or undefined when it was left alone. */
const colors = (input: string) => ansiSpans(input).map((s) => s.style.color);
const texts = (input: string) => ansiSpans(input).map((s) => s.text);

describe('ansiSpans', () => {
  it('leaves a message without escapes as one unstyled run', () => {
    expect(ansiSpans('connection refused')).toEqual([
      { text: 'connection refused', style: {} },
    ]);
  });

  it('splits on the colours a logger writes and keeps the text', () => {
    expect(ansiSpans('\u001b[31merror\u001b[0m: boom')).toEqual([
      { text: 'error', style: { color: 'var(--sev-error-fg)' } },
      { text: ': boom', style: {} },
    ]);
  });

  it('carries a style across the runs that do not change it', () => {
    expect(
      ansiSpans('\u001b[1;32mok\u001b[0m and \u001b[32mfine\u001b[0m'),
    ).toEqual([
      { text: 'ok', style: { bold: true, color: 'var(--success-fg)' } },
      { text: ' and ', style: {} },
      { text: 'fine', style: { color: 'var(--success-fg)' } },
    ]);
  });

  it('turns off one attribute without resetting the others', () => {
    expect(ansiSpans('\u001b[1;4mboth\u001b[24mthen')).toEqual([
      { text: 'both', style: { bold: true, underline: true } },
      { text: 'then', style: { bold: true } },
    ]);
  });

  it('turns underline off with the colon form without clearing colour or bold', () => {
    expect(ansiSpans('\u001b[1;31;4munder\u001b[4:0mplain')).toEqual([
      {
        text: 'under',
        style: { bold: true, color: 'var(--sev-error-fg)', underline: true },
      },
      { text: 'plain', style: { bold: true, color: 'var(--sev-error-fg)' } },
    ]);
  });

  it('drops the background a program set, keeping its foreground', () => {
    expect(ansiSpans('\u001b[48;5;196;31mred\u001b[0m')).toEqual([
      { text: 'red', style: { color: 'var(--sev-error-fg)' } },
    ]);
  });

  it('passes a 256-colour index through as the colour it names', () => {
    // 196 is the cube's pure red; 232 its first grey.
    expect(colors('\u001b[38;5;196mx')).toEqual(['rgb(255, 0, 0)']);
    expect(colors('\u001b[38;5;232mx')).toEqual(['rgb(8, 8, 8)']);
  });

  it('passes a 24-bit colour through unchanged', () => {
    expect(colors('\u001b[38;2;18;52;86mx')).toEqual(['rgb(18, 52, 86)']);
  });

  it('uses the theme’s own tokens for the 16 named colours', () => {
    expect(colors('\u001b[30mx')[0]).toBe('var(--fg-ghost)');
    expect(colors('\u001b[37mx')[0]).toBe('var(--fg)');
    expect(colors('\u001b[91mx')[0]).toBe('var(--sev-error)');
    expect(colors('\u001b[97mx')[0]).toBe('var(--fg)');
  });

  it('removes the sequences a terminal would act on, not print', () => {
    // A progress bar erases its line and moves the cursor; neither is text.
    expect(texts('\u001b[2K\u001b[1Gdownload 50%')).toEqual(['download 50%']);
  });

  it('removes an OSC title, which ends either way it can', () => {
    expect(texts('\u001b]0;build\u0007done')).toEqual(['done']);
    expect(texts('\u001b]8;;https://x\u001b\\link')).toEqual(['link']);
  });

  it.each(['P', 'X', '^', '_'])(
    'removes the full ESC %s control string',
    (introducer) => {
      expect(
        texts(`before\u001b${introducer}1;2|payload\u001b\\after`),
      ).toEqual(['before', 'after']);
      expect(texts(`before\u001b${introducer}truncated`)).toEqual(['before']);
      // BEL ends OSC only; it is part of these strings until ST.
      expect(
        texts(`before\u001b${introducer}one\u0007two\u001b\\after`),
      ).toEqual(['before', 'after']);
    },
  );

  it.each(['(B', ')0', '*B', '+B', '%G', '#8', '$)B'])(
    'consumes the intermediate and final bytes of ESC %s',
    (sequence) => {
      expect(texts(`before\u001b${sequence}after`)).toEqual([
        'before',
        'after',
      ]);
    },
  );

  it.each(['(', '$)'])(
    'drops a truncated escape with intermediate bytes: ESC %s',
    (sequence) => {
      expect(texts(`before\u001b${sequence}`)).toEqual(['before']);
    },
  );

  it.each(['', '\u001b[0m', '\u001b[2K', '\u001bPpayload\u001b\\'])(
    'has no visible runs for a control-only message %j',
    (message) => {
      expect(ansiSpans(message)).toEqual([]);
    },
  );

  it('treats a message cut inside an escape as truncated, not as text', () => {
    expect(texts('half an escape \u001b[38;5')).toEqual(['half an escape ']);
  });

  it('clears what came before a zero and keeps what follows it', () => {
    // Several loggers open a coloured run with `ESC[0;31m`: reset, then red.
    expect(ansiSpans('\u001b[1;0;31mred')).toEqual([
      { text: 'red', style: { color: 'var(--sev-error-fg)' } },
    ]);
    // And `ESC[1;0m` is plain: the zero clears the bold set before it.
    expect(ansiSpans('\u001b[1;0mplain')).toEqual([
      { text: 'plain', style: {} },
    ]);
  });

  it('reads a bare reset as the reset it is', () => {
    expect(ansiSpans('\u001b[1mbold\u001b[mplain')).toEqual([
      { text: 'bold', style: { bold: true } },
      { text: 'plain', style: {} },
    ]);
  });

  it('ignores a colour index it cannot name instead of guessing', () => {
    expect(colors('\u001b[38;5;300mx')).toEqual([undefined]);
  });

  it('reads the colon form of an extended colour like the semicolon one', () => {
    expect(colors('\u001b[38:5:196mx')).toEqual(['rgb(255, 0, 0)']);
    expect(colors('\u001b[38:2::18:52:86mx')).toEqual(['rgb(18, 52, 86)']);
    expect(colors('\u001b[38:2:18:52:86mx')).toEqual(['rgb(18, 52, 86)']);
    expect(ansiSpans('\u001b[1;38:5:196mx')).toEqual([
      { text: 'x', style: { bold: true, color: 'rgb(255, 0, 0)' } },
    ]);
    // The curly style in `4:3` is not a parameter of its own: no italic.
    expect(ansiSpans('\u001b[4:3mx')).toEqual([
      { text: 'x', style: { underline: true } },
    ]);
  });

  it('keeps a malformed 24-bit value out of the style', () => {
    expect(colors('\u001b[38;2;300;0;0mx')).toEqual([undefined]);
  });
});

describe('ansiCss', () => {
  it('blends a literal colour into the text colour so it reads in both themes', () => {
    expect(ansiCss({ color: 'rgb(255, 255, 255)' })?.color).toBe(
      'color-mix(in srgb, rgb(255, 255, 255) 50%, currentColor)',
    );
  });

  it('keeps a theme token as it is', () => {
    expect(ansiCss({ color: 'var(--sev-error-fg)' })?.color).toBe(
      'var(--sev-error-fg)',
    );
  });
});

describe('stripAnsi', () => {
  it('leaves only what the reader sees', () => {
    expect(stripAnsi('\u001b[31mTypeError\u001b[0m: boom')).toBe(
      'TypeError: boom',
    );
    expect(stripAnsi('\u001b[0m')).toBe('');
    expect(stripAnsi('plain')).toBe('plain');
  });
});

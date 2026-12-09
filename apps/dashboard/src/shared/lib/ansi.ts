/**
 * ANSI colour in a log line: the SGR codes a program wrote, turned into
 * segments a component can draw.
 *
 * A logger that colours its own output sends the escape codes as part of the
 * message, and the product used to show them raw (`[31merror[0m`). This file is
 * the half that knows what the codes mean; `shared/ui/components/ansi-text.tsx`
 * is the half that draws them.
 *
 * **Only SGR is interpreted.** Every other escape sequence a terminal would
 * swallow -- a cursor move, an erase-line from a progress bar, an OSC title --
 * is removed and leaves no trace, because the alternative is a message with
 * `[2K` in the middle of it. Background colours are consumed the same way and
 * not applied: there is no token that pairs a filled background with readable
 * text in both themes, and a log line is already read on the surface it sits
 * on.
 *
 * **The colours are the theme's, not the emitter's.** `31` asks for "red", and
 * what red means here is the severity red the product already uses, so a line
 * stays readable after the theme switch instead of pinning the terminal's own
 * palette. The 256-colour cube and 24-bit values are the exception: those are
 * arbitrary colours the emitter chose, so they are passed through as they are.
 */

/** What one run of text asks to look like. Absent means "as the line is". */
export interface AnsiStyle {
  /** A CSS colour: a token reference, or `rgb()` for 256/24-bit values. */
  color?: string;
  bold?: boolean;
  dim?: boolean;
  italic?: boolean;
  underline?: boolean;
  strike?: boolean;
}

export interface AnsiSpan {
  text: string;
  style: AnsiStyle;
}

/**
 * What a run's style becomes in CSS. Deliberately a plain shape rather than
 * React's `CSSProperties`: this file is part of the portable core, and the rule
 * that keeps that core framework-free is what makes it testable in Node.
 */
export interface AnsiCss {
  color?: string;
  fontWeight?: number;
  opacity?: number;
  fontStyle?: 'italic';
  textDecoration?: string;
}

/**
 * A run's style as CSS, or `undefined` when it asks for nothing.
 *
 * The colour arrives as `var(--token)`, so the run follows the theme; bold and
 * dim are relative rather than a fixed weight, so a monospace line looks the
 * same in every size the product sets it in.
 */
export function ansiCss(style: AnsiStyle): AnsiCss | undefined {
  const decoration = [
    style.underline ? 'underline' : null,
    style.strike ? 'line-through' : null,
  ].filter((line): line is string => line !== null);

  if (
    !style.color &&
    !style.bold &&
    !style.dim &&
    !style.italic &&
    decoration.length === 0
  ) {
    return undefined;
  }

  return {
    // A token already reads in both themes. A literal colour was picked for a
    // dark terminal, so it is blended halfway into the text colour, as Sentry
    // does: white stays legible on the light theme.
    color: style.color?.startsWith('rgb(')
      ? `color-mix(in srgb, ${style.color} 50%, currentColor)`
      : style.color,
    fontWeight: style.bold ? 600 : undefined,
    opacity: style.dim ? 0.7 : undefined,
    fontStyle: style.italic ? 'italic' : undefined,
    textDecoration: decoration.length > 0 ? decoration.join(' ') : undefined,
  };
}

const ESC = '\u001b';
const BEL = '\u0007';

/**
 * The 16 colours a terminal names, mapped onto the tokens that mean the same
 * thing here. Black and white are the grey ramp rather than true black and
 * white: this is a dark product, and `30` on black would be invisible.
 *
 * The product owns one blue, one magenta and one aqua, so a bright variant of
 * those reuses its normal one instead of inventing a second colour. Red,
 * yellow and green have a mark and a text tone, which is exactly the normal and
 * bright distinction a terminal draws.
 */
const PALETTE = [
  'var(--fg-ghost)', // 0 black
  'var(--sev-error-fg)', // 1 red
  'var(--success-fg)', // 2 green
  'var(--sev-warning-fg)', // 3 yellow
  'var(--chart-1)', // 4 blue
  'var(--chart-5)', // 5 magenta
  'var(--chart-3)', // 6 cyan
  'var(--fg)', // 7 white
  'var(--fg-subtle)', // 8 bright black
  'var(--sev-error)', // 9 bright red
  'var(--success)', // 10 bright green
  'var(--sev-warning)', // 11 bright yellow
  'var(--chart-1)', // 12 bright blue
  'var(--chart-5)', // 13 bright magenta
  'var(--chart-3)', // 14 bright cyan
  'var(--fg)', // 15 bright white
];

/** The 6 levels each channel of the 256-colour cube takes. */
const CUBE = [0, 95, 135, 175, 215, 255];

const rgb = (r: number, g: number, b: number) => `rgb(${r}, ${g}, ${b})`;

/** An index from `38;5;n`, whose meaning xterm fixed decades ago. */
function indexedColor(index: number): string | undefined {
  if (index < 16) return PALETTE[index];
  if (index < 232) {
    const c = index - 16;
    return rgb(
      CUBE[Math.floor(c / 36)],
      CUBE[Math.floor(c / 6) % 6],
      CUBE[c % 6],
    );
  }
  if (index < 256) {
    const grey = 8 + (index - 232) * 10;
    return rgb(grey, grey, grey);
  }
  return undefined;
}

interface Escape {
  /** Where the sequence ends: the first character after it. */
  end: number;
  /** The SGR parameters, or `null` for a sequence that is not SGR. */
  params: number[] | null;
}

/**
 * Read the escape sequence at `at`, whatever kind it is.
 *
 * CSI runs from `ESC [` to the first byte in `@`-`~`; control strings run to
 * `ESC \` (OSC also accepts BEL). Other escapes include any intermediate
 * bytes before their final byte. An unterminated
 * sequence swallows the rest: a message cut mid-escape is a truncated message,
 * not text with a stray bracket in it.
 */
function readEscape(text: string, at: number): Escape {
  const next = text[at + 1];
  if (next === '[') return readCsi(text, at);
  if (next === ']') return readControlString(text, at, true);
  if (next === 'P' || next === 'X' || next === '^' || next === '_') {
    return readControlString(text, at, false);
  }
  let end = at + 1;
  while (
    end < text.length &&
    text.charCodeAt(end) >= 0x20 &&
    text.charCodeAt(end) <= 0x2f
  ) {
    end += 1;
  }
  return { end: Math.min(end + 1, text.length), params: null };
}

/** `ESC [` … `<final byte>`: SGR when the final byte is `m`, dropped otherwise. */
function readCsi(text: string, at: number): Escape {
  for (let i = at + 2; i < text.length; i++) {
    const code = text.charCodeAt(i);
    if (code < 0x40 || code > 0x7e) continue;
    if (text[i] !== 'm') return { end: i + 1, params: null };
    const body = text.slice(at + 2, i);
    return {
      end: i + 1,
      params: body === '' ? [0] : body.split(';').flatMap(sgrGroup),
    };
  }
  return { end: text.length, params: null };
}

/**
 * One `;`-separated SGR parameter, with its `:` sub-parameters. `38:5:n` and
 * `38:2::r:g:b` (the empty field is the colour space) read like their `;`
 * forms; any other sub-parameter, such as the curly style in `4:3`, is
 * dropped so it is not mistaken for a parameter of its own.
 */
function sgrGroup(group: string): number[] {
  if (!group.includes(':')) return [Number(group)];
  const parts = group.split(':');
  if (parts[0] === '4' && parts[1] === '0') return [24];
  if (parts[0] !== '38' && parts[0] !== '48') return [Number(parts[0])];
  if (parts[1] === '2' && parts.length === 6) parts.splice(2, 1);
  return parts.map(Number);
}

/** OSC, DCS, SOS, PM and APC payloads are not message text. */
function readControlString(text: string, at: number, osc: boolean): Escape {
  for (let i = at + 2; i < text.length; i++) {
    if (osc && text[i] === BEL) return { end: i + 1, params: null };
    if (text[i] === ESC && text[i + 1] === '\\') {
      return { end: i + 2, params: null };
    }
  }
  return { end: text.length, params: null };
}

/**
 * A colour introduced by `38` or `48`: `5;n` for an index, `2;r;g;b` for the
 * literal value. Returns how many parameters it read so the caller's cursor
 * lands after them -- reading them as colours of their own is how a background
 * `48;5;196` turns the following `31` into cyan.
 */
function extendedColor(
  params: number[],
  at: number,
): { color?: string; read: number } {
  const kind = params[at];
  if (kind === 5) {
    return { color: indexedColor(params[at + 1]), read: 2 };
  }
  if (kind === 2) {
    const [r, g, b] = [params[at + 1], params[at + 2], params[at + 3]];
    const valid = [r, g, b].every(
      (v) => Number.isInteger(v) && v >= 0 && v <= 255,
    );
    return { color: valid ? rgb(r, g, b) : undefined, read: 4 };
  }
  // Not a form this understands; skip the marker alone.
  return { read: 1 };
}

/** The boolean attributes: everything a style can carry except the colour. */
type AnsiFlag = Exclude<keyof AnsiStyle, 'color'>;

/** The attribute parameters, as what each one turns on and off. */
const ATTRIBUTES: Record<number, { on?: AnsiFlag; off?: (keyof AnsiStyle)[] }> =
  {
    1: { on: 'bold' },
    2: { on: 'dim' },
    3: { on: 'italic' },
    4: { on: 'underline' },
    9: { on: 'strike' },
    22: { off: ['bold', 'dim'] },
    23: { off: ['italic'] },
    24: { off: ['underline'] },
    29: { off: ['strike'] },
    39: { off: ['color'] },
  };

/**
 * A colour parameter: the 16 named ones, or the extended form that carries its
 * own parameters. `null` when `p` is neither.
 *
 * A background (`48`) is read so its parameters are skipped, then dropped:
 * there is no token that pairs a filled background with readable text in both
 * themes.
 */
function applyColorParam(
  style: AnsiStyle,
  p: number,
  params: number[],
  at: number,
): { style: AnsiStyle; read: number } | null {
  let color: string | undefined;

  if (p >= 30 && p <= 37) {
    color = PALETTE[p - 30];
  } else if (p >= 90 && p <= 97) {
    color = PALETTE[p - 90 + 8];
  } else if (p === 38 || p === 48) {
    const extended = extendedColor(params, at + 1);
    return {
      style:
        p === 38 && extended.color
          ? { ...style, color: extended.color }
          : style,
      read: 1 + extended.read,
    };
  } else {
    return null;
  }

  return { style: { ...style, color }, read: 1 };
}

/**
 * What one SGR parameter does to the style in force.
 *
 * Split out of `applySgr` because the parameter list is long and mostly
 * one-liners: as a flat chain it is one deeply nested branch after another,
 * and the interesting case -- a colour with its own parameters -- is easiest to
 * read when it stands alone.
 */
function applySgrParam(
  style: AnsiStyle,
  params: number[],
  at: number,
): { style: AnsiStyle; read: number } {
  const p = params[at];

  // A zero resets what came before it in the list, not what comes after:
  // `ESC[0;31m` is "clear, then red", which is how several loggers open a
  // coloured run. Handling it in `applySgr` keeps the ordering right.
  if (p === 0) return { style: {}, read: 1 };

  const attribute = ATTRIBUTES[p];
  if (attribute) {
    const next = { ...style };
    if (attribute.on) next[attribute.on] = true;
    for (const key of attribute.off ?? []) delete next[key];
    return { style: next, read: 1 };
  }

  return applyColorParam(style, p, params, at) ?? { style, read: 1 };
}

/** The style after one SGR parameter list, without mutating `style`. */
function applySgr(style: AnsiStyle, params: number[]): AnsiStyle {
  let next = style;

  for (let i = 0; i < params.length; ) {
    const step = applySgrParam(next, params, i);
    next = step.style;
    i += step.read;
  }

  return next;
}

/**
 * `input` as runs of text with the style in force at each one. A message
 * without escapes comes back as one span with an empty style, so a caller can
 * tell the ordinary case apart and draw it without spans.
 */
export function ansiSpans(input: string): AnsiSpan[] {
  const spans: AnsiSpan[] = [];
  let style: AnsiStyle = {};
  let text = '';

  const flush = () => {
    if (text === '') return;
    spans.push({ text, style });
    text = '';
  };

  let at = 0;
  while (at < input.length) {
    if (input[at] !== ESC) {
      text += input[at];
      at += 1;
      continue;
    }
    const sequence = readEscape(input, at);
    flush();
    if (sequence.params) style = applySgr(style, sequence.params);
    at = sequence.end;
  }
  flush();

  return spans;
}

/** `input` as the reader sees it: every escape gone. For text, titles, copies. */
export function stripAnsi(input: string): string {
  return input.includes(ESC)
    ? ansiSpans(input)
        .map((span) => span.text)
        .join('')
    : input;
}

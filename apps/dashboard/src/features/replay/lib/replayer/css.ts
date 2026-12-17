/**
 * The states that only a live pointer or focus gives an element. Nobody is
 * hovering the page being replayed, so the player marks the element with an
 * attribute instead, which weighs the same as the pseudo-class it stands for.
 */
export const STATE_ATTRIBUTE = {
  hover: 'data-replay-hover',
  focus: 'data-replay-focus',
  'focus-within': 'data-replay-focus-within',
  'focus-visible': 'data-replay-focus-visible',
} as const;

/**
 * What to rewrite, or to step over: escapes (`.hover\:x`), strings, addresses
 * and comments read as they are. `@media (hover:hover)` is no state either.
 */
const TOKEN =
  /\\[\s\S]|"(?:\\[\s\S]|[^"\\\n])*"?|'(?:\\[\s\S]|[^'\\\n])*'?|url\((?:\\[\s\S]|[^"'()\\])*|\/\*[\s\S]*?(?:\*\/|$)|(?<!\((?:any-)?hover\s*):(hover|focus-within|focus-visible|focus)(?![\w-])|(?<=\(\s*)(min|max)-device-(width|height)\b/gi;

/** A recorded stylesheet, as it has to read inside the player. */
export function playableCss(css: string): string {
  return css.replace(TOKEN, (text, state?: string, bound?: string, side?) => {
    if (bound) return `${bound}-${side}`;
    if (!state) return text;
    const name = state.toLowerCase() as keyof typeof STATE_ATTRIBUTE;
    return `[${STATE_ATTRIBUTE[name]}]`;
  });
}

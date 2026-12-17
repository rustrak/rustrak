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

// Not an escaped class name (`.hover\:x`), nor `@media (hover:hover)`.
const STATE =
  /(?<!\\|\((?:any-)?hover\s*):(hover|focus-within|focus-visible|focus)(?![\w-])/g;

/** A recorded stylesheet, as it has to read inside the player. */
export function playableCss(css: string): string {
  return css
    .replace(
      STATE,
      (_, state: keyof typeof STATE_ATTRIBUTE) => `[${STATE_ATTRIBUTE[state]}]`,
    )
    .replace(/\b(min|max)-device-(width|height)\b/g, '$1-$2');
}

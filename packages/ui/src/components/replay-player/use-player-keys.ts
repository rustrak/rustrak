import { type RefObject, useEffect } from 'react';

/** Where every key is somebody else's. */
const OWN_KEYS = [
  'input:not([type=range])',
  'textarea',
  'select',
  '[contenteditable]',
  '[role=menu]',
  '[role=dialog]',
  '[role=alertdialog]',
  '[role=tab]',
  '[role=radio]',
].join();

/**
 * Where Space is: on whatever was reached with the keyboard, it presses it. A
 * button just clicked is not one of them: Space after it plays, as it does
 * after clicking the timeline.
 */
const OWN_SPACE = 'button:focus-visible, a:focus-visible';

/** Whether somebody else has answered the key, or is about to. */
function isTaken(event: KeyboardEvent): boolean {
  if (event.defaultPrevented) return true;
  if (event.metaKey || event.ctrlKey || event.altKey) return true;
  const own = event.key === ' ' ? `${OWN_KEYS}, ${OWN_SPACE}` : OWN_KEYS;
  return event.target instanceof Element && event.target.closest(own) !== null;
}

/**
 * The player's keys, by the name the browser gives each. They are heard inside
 * the player, or anywhere on the page when it is the page's whole subject. A
 * handler that returns `false` leaves the key alone.
 */
export function usePlayerKeys(
  root: RefObject<HTMLElement | null>,
  everywhere: boolean,
  keys: Record<string, () => unknown>,
) {
  // Every render, because the handlers read the playhead of this one.
  useEffect(() => {
    // On the window either way: whatever has the focus answers first, and a
    // key it took arrives here already prevented.
    const onKeyDown = (event: KeyboardEvent) => {
      if (isTaken(event)) return;
      const inside = root.current?.contains(event.target as Node);
      if (!everywhere && !inside) return;
      const handler = keys[event.key];
      if (handler && handler() !== false) event.preventDefault();
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  });
}

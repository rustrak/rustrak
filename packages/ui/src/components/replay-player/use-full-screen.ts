import { useEffect, useRef, useState } from 'react';

/**
 * Full screen, as the document's and not the player's element: menus and
 * tooltips open in the body, which a full screen element would hide. The
 * player covers the window by itself, so where the browser refuses or has no
 * full screen (an iPhone), filling the window is what is left.
 */
export function useFullScreen() {
  const [full, setFull] = useState(false);
  const wanted = useRef(false);

  useEffect(() => {
    if (!full) return;
    wanted.current = true;
    // Escape is the browser's while it is in full screen: this hears of it.
    const onChange = () => {
      if (!document.fullscreenElement) setFull(false);
    };
    document.addEventListener('fullscreenchange', onChange);
    document.documentElement
      .requestFullscreen?.()
      // Left before the browser got there: it has to leave as well.
      .then(() => wanted.current || leave())
      .catch(() => {});
    return () => {
      wanted.current = false;
      document.removeEventListener('fullscreenchange', onChange);
      leave();
    };
  }, [full]);

  return [full, setFull] as const;
}

function leave() {
  if (document.fullscreenElement) document.exitFullscreen().catch(() => {});
}

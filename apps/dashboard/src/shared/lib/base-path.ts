/**
 * The path the dashboard is served under: `/rustrak` for
 * `https://example.com/rustrak`, `''` at the root of a host.
 *
 * The bundle is built once, for the root. The server knows the path from
 * `PUBLIC_URL` and writes it into the shell it hands out, as the
 * `rustrak-base` meta tag (`Dashboard::under` in `routes/dashboard.rs`). The
 * router adds it to every link by itself, so only an address the router does
 * not draw needs `withBase`: an attachment, a script, a link to copy.
 *
 * The server answers without the path too (`http://10.0.0.5:8080/` skips the
 * proxy), and the router then moves the page to its address with it. The
 * session cookie covers that address only, so there is no root to stay at.
 */
let base: string | undefined;

/**
 * Read on first use rather than at import, and once: `document` does not
 * exist in the Node process that runs the tests, and the path cannot change
 * while the page lives.
 */
export function basePath(): string {
  if (typeof document === 'undefined') return '';
  base ??= (
    document.querySelector<HTMLMetaElement>('meta[name="rustrak-base"]')
      ?.content ?? ''
  ).replace(/\/+$/, '');
  return base;
}

/** A path on this server, as the browser has to ask for it. */
export function withBase(path: string): string {
  return `${basePath()}${path}`;
}

/** The whole address of `path`, for a link that leaves the page. */
export function absoluteUrl(path: string): string {
  return `${window.location.origin}${withBase(path)}`;
}

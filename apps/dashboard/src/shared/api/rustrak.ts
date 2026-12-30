import { RustrakClient } from '@rustrak/client';
import { absoluteUrl } from '@/shared/lib/base-path';

/**
 * One client for the whole application, built against this page's own
 * origin (and base path, see `shared/lib/base-path.ts`). That is the design,
 * not a fallback: the server that hands out the dashboard answers `/api` too
 * (or Vite and nginx proxy it), so the session cookie stays first-party and
 * nothing is cross-origin. See the dashboard's CLAUDE.md.
 *
 * Built on first use rather than at import: `window` does not exist in the
 * Node process that runs the tests.
 */
let client: RustrakClient | undefined;

export function api(): RustrakClient {
  client ??= new RustrakClient({ baseUrl: absoluteUrl('') });
  return client;
}

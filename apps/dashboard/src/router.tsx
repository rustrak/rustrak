import type { QueryClient } from '@tanstack/react-query';
import { createRouter } from '@tanstack/react-router';
import { basePath } from '@/shared/lib/base-path';
import { lastIssueSort } from '@/shared/lib/last-pick';
import { pageTransition } from '@/shared/lib/page-transition';
import { lastPeriod } from '@/shared/lib/period';
import { NotFoundScreen } from '@/shared/ui/components/not-found-screen';
import { RouteError } from '@/shared/ui/components/route-error';
import { routeTree } from './routeTree.gen';

/** Below `md`, where the page slides like an app's, unless asked not to. */
const animatesPages = () =>
  window.matchMedia('(width < 48rem)').matches &&
  !window.matchMedia('(prefers-reduced-motion: reduce)').matches;

/**
 * The router.
 *
 * `basepath` is where the server says it is reached (`shared/lib/base-path.ts`),
 * `/` for most. The router takes it off every address it reads and adds it to
 * every one it writes, so routes, links and `navigate` are written without it.
 */
export function createAppRouter(queryClient: QueryClient) {
  const router = createRouter({
    routeTree,
    basepath: basePath() || '/',
    context: { queryClient },
    // No pending timing here: loaders never wait, so a navigation commits at
    // once and the page's own `pendingComponent` is what shows while its
    // reads are in flight (see "Where the data comes from" in CLAUDE.md).
    // Hovering a link starts its reads. Whether a read is fresh enough to
    // skip is the query cache's decision, not the router's: with the router's
    // own 30s preload cache on top, a preload could hold a loader result that
    // the cache has since invalidated.
    defaultPreload: 'intent',
    defaultPreloadStaleTime: 0,
    defaultNotFoundComponent: NotFoundScreen,
    defaultErrorComponent: RouteError,
    // Scroll restoration is what a browser does for a document and what a
    // client-routed application has to do for itself. Without it, following a
    // link from halfway down the issues list opens the issue halfway down.
    scrollRestoration: true,
    // On a phone a navigation moves the page the way an app's would: deeper
    // slides in from the right, back slides in from the left, a tab
    // cross-fades (`shared/lib/page-transition.ts`; the motion is in
    // `styles.css`). A desktop navigates in place, as it always has.
    defaultViewTransition: {
      types: ({ fromLocation, toLocation }) =>
        animatesPages() ? pageTransition(fromLocation, toLocation) : false,
    },
  });
  // Before the new page's loaders read them: see `createLastPick`.
  router.subscribe('onBeforeNavigate', ({ hrefChanged, toLocation }) => {
    if (!hrefChanged) return;
    lastPeriod.enter(toLocation.search);
    lastIssueSort.enter(toLocation.search);
  });
  return router;
}

declare module '@tanstack/react-router' {
  interface Register {
    router: ReturnType<typeof createAppRouter>;
  }
}

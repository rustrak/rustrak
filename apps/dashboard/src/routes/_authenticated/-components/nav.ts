import type { Product, Resource } from '@rustrak/client';
import {
  AgentsIcon,
  AppearanceIcon,
  CronsIcon,
  FacetsIcon,
  FeedbackIcon,
  type IconComponent,
  InfoIcon,
  IntegrationsIcon,
  IssuesIcon,
  LinkIcon,
  LogsIcon,
  MemberIcon,
  MetricsIcon,
  NetworkIcon,
  NotificationIcon,
  OverviewIcon,
  PerformanceIcon,
  PluginsIcon,
  ReleasesIcon,
  ReplaysIcon,
  SecurityIcon,
  SettingsIcon,
  StorageIcon,
  TeamIcon,
  TokensIcon,
  WebVitalsIcon,
} from '@rustrak/ui';
import {
  keepsProduct,
  orderedProducts,
} from '@/features/project/model/products';
import { reportsWebVitals } from '@/features/web-vital/model/web-vitals';
import type { Permissions } from '@/shared/lib/permissions';

/**
 * Every page the sidebar and the command bar lead to, in one table, so both
 * offer the same pages to the same reader.
 *
 * `command` is what the command bar adds to it; the label is the sidebar's
 * own, so the two cannot name a page differently. Its keys are message keys
 * resolved at render time; `keywords` is never rendered, it only widens what
 * the matcher accepts ("logout" reaches Account, "apm" reaches Performance).
 * The keywords are English-only by design: they carry platform and product
 * vocabulary, which does not get translated.
 */
export interface NavPage {
  key: string;
  icon: IconComponent;
  /** Absolute for instance pages; appended to `/projects/$id` for a project's. */
  href: string;
  /** Instance pages: shown only to who may open it; absent means everyone. */
  visible?: (p: Permissions) => boolean;
  /** Project pages: shown only to who may read this on that project. */
  reads?: Resource;
  /** The product a project page shows, when a project can turn it off. */
  product?: Product;
  /** Project pages: only for a project on a platform this page is about. */
  platforms?: (platform: string | null) => boolean;
  command: {
    descriptionKey: string;
    keywords?: string[];
  };
  /** Where a workspace settings page is listed: see `workspaceGroups`. */
  group?: WorkspaceGroup;
  /** Still in beta: the sidebar says so beside its name. */
  beta?: boolean;
}

type WorkspaceGroup = 'access' | 'connections' | 'system';

const GROUPS: { group: WorkspaceGroup; label: string }[] = [
  // Who gets in and what they may do.
  { group: 'access', label: 'groupAccess' },
  // What connects to Rustrak or extends it.
  { group: 'connections', label: 'groupConnections' },
  // The instance itself.
  { group: 'system', label: 'groupSystem' },
];

/**
 * The workspace settings the reader may open, by group, leaving out a group
 * with none: the sidebar and the phone's sheet both list these.
 */
export function workspaceGroups(
  permissions: Permissions,
): { label: string; pages: NavPage[] }[] {
  return GROUPS.map(({ group, label }) => ({
    label,
    pages: WORKSPACE_SETTINGS.filter(
      (page) => page.group === group && allowed(page, permissions),
    ),
  })).filter((g) => g.pages.length > 0);
}

export const canSeeTeam = (p: Permissions) =>
  p.can('users', 'read') || p.can('invitations', 'read');

export const ACCOUNT_SETTINGS: NavPage[] = [
  {
    key: 'profile',
    icon: MemberIcon,
    href: '/settings/profile',
    command: {
      descriptionKey: 'commands.accountDescription',
      keywords: ['profile', 'password', 'me', 'logout'],
    },
  },
  {
    key: 'preferences',
    icon: AppearanceIcon,
    href: '/settings/preferences',
    command: {
      descriptionKey: 'commands.appearanceDescription',
      keywords: ['theme', 'dark', 'light'],
    },
  },
];

export const WORKSPACE_SETTINGS: NavPage[] = [
  {
    key: 'team',
    group: 'access',
    icon: TeamIcon,
    href: '/settings/team',
    visible: canSeeTeam,
    command: {
      descriptionKey: 'commands.teamDescription',
      keywords: ['invite', 'people'],
    },
  },
  {
    key: 'roles',
    group: 'access',
    icon: SecurityIcon,
    href: '/settings/roles',
    visible: (p) => p.can('roles', 'read'),
    command: {
      descriptionKey: 'commands.rolesDescription',
      keywords: ['permissions', 'access', 'rbac'],
    },
  },
  {
    key: 'apiTokens',
    group: 'access',
    icon: TokensIcon,
    href: '/settings/tokens',
    command: {
      descriptionKey: 'commands.apiTokensDescription',
      keywords: ['auth', 'bearer', 'secret'],
    },
  },
  {
    key: 'integrations',
    group: 'connections',
    icon: IntegrationsIcon,
    href: '/settings/integrations',
    visible: (p) => p.can('integrations', 'read'),
    command: {
      descriptionKey: 'commands.integrationsDescription',
      keywords: ['slack', 'webhook', 'custom webhook', 'email'],
    },
  },
  {
    key: 'plugins',
    group: 'connections',
    beta: true,
    icon: PluginsIcon,
    href: '/settings/plugins',
    visible: (p) => p.isOwner,
    command: {
      descriptionKey: 'commands.pluginsDescription',
      keywords: ['plugins', 'extensions', 'install', 'analytics'],
    },
  },
  {
    key: 'mcp',
    group: 'connections',
    icon: AgentsIcon,
    href: '/settings/mcp',
    command: {
      descriptionKey: 'commands.mcpDescription',
      keywords: ['mcp', 'ai', 'claude', 'cursor'],
    },
  },
  {
    key: 'storage',
    group: 'system',
    icon: StorageIcon,
    href: '/settings/storage',
    visible: (p) => p.can('storage', 'read'),
    command: {
      descriptionKey: 'commands.storageDescription',
      keywords: ['retention', 'cleanup', 'source maps', 'disk'],
    },
  },
  {
    key: 'instance',
    group: 'system',
    icon: InfoIcon,
    href: '/settings/instance',
    command: {
      descriptionKey: 'commands.aboutDescription',
      keywords: ['version', 'build'],
    },
  },
];

/** A project's settings pages, appended to `/projects/$id`. */
export const PROJECT_SETTINGS: NavPage[] = [
  {
    key: 'general',
    icon: SettingsIcon,
    href: '/settings/general',
    reads: 'project',
    command: {
      descriptionKey: 'commands.generalDescription',
      keywords: ['rename', 'slug', 'delete'],
    },
  },
  {
    key: 'data',
    icon: FacetsIcon,
    href: '/settings/data',
    reads: 'project',
    command: {
      descriptionKey: 'commands.dataDescription',
      keywords: ['rate limit', 'quota', 'scrubbing'],
    },
  },
  {
    key: 'clientKeys',
    icon: TokensIcon,
    href: '/settings/client-keys',
    reads: 'client-keys',
    command: {
      descriptionKey: 'commands.clientKeysDescription',
      keywords: ['dsn', 'sdk', 'setup', 'install'],
    },
  },
  {
    key: 'github',
    icon: LinkIcon,
    href: '/settings/github',
    reads: 'project-github',
    command: {
      descriptionKey: 'commands.githubDescription',
      keywords: [
        'github',
        'gitlab',
        'gitea',
        'forgejo',
        'repository',
        'codeowners',
      ],
    },
  },
  {
    key: 'members',
    icon: TeamIcon,
    href: '/settings/members',
    reads: 'project-members',
    command: {
      descriptionKey: 'commands.membersDescription',
      keywords: ['access', 'people'],
    },
  },
];

export const OVERVIEW: NavPage = {
  key: 'overview',
  icon: OverviewIcon,
  href: '',
  reads: 'project',
  command: {
    descriptionKey: 'commands.overviewDescription',
    keywords: ['overview', 'dashboard', 'home'],
  },
};

/** A project's pages under their sidebar headings. */
export const PROJECT_GROUPS: {
  label: 'groupTriage' | 'groupExplore' | 'groupInsights' | 'groupMonitors';
  pages: NavPage[];
}[] = [
  {
    label: 'groupTriage',
    pages: [
      {
        key: 'issues',
        icon: IssuesIcon,
        href: '/issues',
        reads: 'issues',
        product: 'issues',
        command: {
          descriptionKey: 'commands.issuesDescription',
          keywords: ['issues', 'errors', 'exceptions', 'crashes'],
        },
      },
      {
        key: 'feedback',
        icon: FeedbackIcon,
        href: '/feedback',
        reads: 'issues',
        product: 'feedback',
        command: {
          descriptionKey: 'commands.feedbackDescription',
          keywords: ['feedback', 'user reports', 'widget'],
        },
      },
    ],
  },
  {
    label: 'groupExplore',
    pages: [
      {
        key: 'performance',
        icon: PerformanceIcon,
        href: '/performance',
        reads: 'performance',
        product: 'performance',
        command: {
          descriptionKey: 'commands.performanceDescription',
          keywords: [
            'performance',
            'apm',
            'transactions',
            'spans',
            'traces',
            'latency',
          ],
        },
      },
      {
        key: 'logs',
        icon: LogsIcon,
        href: '/logs',
        reads: 'logs',
        product: 'logs',
        command: {
          descriptionKey: 'commands.logsDescription',
          keywords: ['logs', 'stream'],
        },
      },
      {
        key: 'metrics',
        icon: MetricsIcon,
        href: '/metrics',
        reads: 'metrics',
        product: 'metrics',
        command: {
          descriptionKey: 'commands.metricsDescription',
          keywords: ['metrics', 'counters', 'gauges', 'distributions'],
        },
      },
      {
        key: 'releases',
        icon: ReleasesIcon,
        href: '/releases',
        reads: 'releases',
        product: 'releases',
        command: {
          descriptionKey: 'commands.releasesDescription',
          keywords: ['releases', 'deploys', 'versions', 'health', 'sessions'],
        },
      },
      {
        key: 'replays',
        icon: ReplaysIcon,
        href: '/replays',
        reads: 'replays',
        product: 'replays',
        command: {
          descriptionKey: 'commands.replaysDescription',
          keywords: ['replays', 'session replay', 'rrweb', 'recording'],
        },
      },
    ],
  },
  {
    label: 'groupInsights',
    pages: [
      {
        key: 'webVitals',
        icon: WebVitalsIcon,
        href: '/web-vitals',
        reads: 'performance',
        product: 'performance',
        // Only a browser measures them: a backend's or a phone's would be
        // an empty page.
        platforms: reportsWebVitals,
        command: {
          descriptionKey: 'commands.webVitalsDescription',
          keywords: [
            'web vitals',
            'lcp',
            'inp',
            'cls',
            'core web vitals',
            'frontend',
          ],
        },
      },
      {
        key: 'agents',
        icon: AgentsIcon,
        href: '/agents',
        reads: 'performance',
        product: 'agents',
        command: {
          descriptionKey: 'commands.agentsDescription',
          keywords: ['agents', 'ai', 'llm', 'traces'],
        },
      },
    ],
  },
  {
    label: 'groupMonitors',
    pages: [
      {
        key: 'crons',
        icon: CronsIcon,
        href: '/crons',
        reads: 'monitors',
        product: 'crons',
        command: {
          descriptionKey: 'commands.cronsDescription',
          keywords: [
            'crons',
            'monitors',
            'check-ins',
            'heartbeat',
            'scheduled jobs',
          ],
        },
      },
      {
        // Belongs to no product: nothing an SDK sends feeds it.
        key: 'uptime',
        icon: NetworkIcon,
        href: '/uptime',
        reads: 'uptime',
        command: {
          descriptionKey: 'commands.uptimeDescription',
          keywords: ['uptime', 'monitors', 'health check', 'url', 'downtime'],
        },
      },
      {
        // Belongs to no product, so a project cannot turn it off.
        key: 'alerts',
        icon: NotificationIcon,
        href: '/alerts',
        reads: 'alert-rules',
        command: {
          descriptionKey: 'commands.alertsDescription',
          keywords: ['rules', 'notifications'],
        },
      },
    ],
  },
];

/**
 * A group's pages as the sidebar draws them: its products in the project's
 * saved order, then the pages no product owns.
 */
export function inProductOrder(
  pages: NavPage[],
  saved: readonly Product[] = [],
): NavPage[] {
  const rank = orderedProducts(saved);
  const of = (page: NavPage) =>
    page.product ? rank.indexOf(page.product) : rank.length;
  return [...pages].sort((a, b) => of(a) - of(b));
}

/** Every page of a project, in the sidebar's default order. */
export const PROJECT_PAGES: NavPage[] = [
  OVERVIEW,
  ...PROJECT_GROUPS.flatMap((group) => inProductOrder(group.pages)),
];

/** Whether the reader may open this page; `projectId` for a project's. */
export function allowed(
  page: NavPage,
  permissions: Permissions,
  projectId?: number,
): boolean {
  if (
    page.reads === 'project-github' &&
    projectId !== undefined &&
    (permissions.can('project-gitlab', 'read', projectId) ||
      permissions.can('project-gitea', 'read', projectId))
  )
    return true;
  if (page.reads && projectId !== undefined) {
    return permissions.can(page.reads, 'read', projectId);
  }
  return page.visible?.(permissions) ?? true;
}

/**
 * Whether a project's page is offered: the reader may open it and the project
 * keeps its product. The sidebar and the command bar both ask this.
 */
export function shownInProject(
  page: NavPage,
  permissions: Permissions,
  project: {
    id: number;
    disabled_products: readonly Product[];
    platform: string | null;
  },
): boolean {
  return (
    allowed(page, permissions, project.id) &&
    (!page.product || keepsProduct(project.disabled_products, page.product)) &&
    (page.platforms?.(project.platform) ?? true)
  );
}

/** Whether `pathname` is `href` or a page under it. */
export const isUnder = (pathname: string, href: string) =>
  pathname === href || pathname.startsWith(`${href}/`);

/**
 * Whether the URL is a settings page: the instance's or any project's. The old
 * `settings/alerts` address, which redirects to the project's alerts page, is
 * not one: it keeps the project's sidebar while the redirect lands.
 *
 * The path alone decides. The location moves as soon as a navigation starts,
 * before the project's loader has answered, and waiting on the project made
 * the sidebar leave settings for a frame and slide back in.
 */
export function isSettingsPath(pathname: string): boolean {
  return /^\/settings(\/|$)|^\/projects\/[^/]+\/settings(?!\/alerts)(\/|$)/.test(
    pathname,
  );
}

/** Where the docs live, linked from the sidebar's foot and from More. */
export const DOCS_URL = 'https://rustrak.dev';

/** The page the URL is in. Overview only on its exact path. */
export function activePage(
  pathname: string,
  base: string,
): NavPage | undefined {
  return PROJECT_PAGES.find((page) =>
    page.href === ''
      ? pathname === base || pathname === `${base}/`
      : isUnder(pathname, `${base}${page.href}`),
  );
}

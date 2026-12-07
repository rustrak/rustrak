import type { CreateTeamUser, SsoConfigResponse } from '@rustrak/client';

/**
 * How often the login page asks again for `/auth/sso/config`.
 *
 * Only a provider that is configured (it has a name) but not discovered yet is
 * worth waiting for: the server retries discovery in the background and the
 * button should appear once it lands. An instance without SSO answers
 * `enabled: false` forever, and polling it would be a request every five
 * seconds for nothing.
 */
export function ssoConfigPollInterval(
  config: SsoConfigResponse | undefined,
): number | false {
  return config?.enabled === false && config.provider_name != null
    ? 5000
    : false;
}

/**
 * Whether the team page offers creating an account ahead of its first SSO
 * sign-in.
 *
 * Configured is enough, discovered is not needed: the server only reads the
 * settings to create one. Without SSO the account could never sign in, so the
 * server refuses it and the page does not offer it.
 */
export function offersAccountsAhead(
  config: SsoConfigResponse | undefined,
  canCreateUsers: boolean,
): boolean {
  return canCreateUsers && config?.provider_name != null;
}

/** Body of `team.createUser`. A blank subject lets the email claim link it. */
export function createAheadBody(input: {
  email: string;
  admin: boolean;
  subject: string;
}): CreateTeamUser {
  const subject = input.subject.trim();
  return {
    email: input.email,
    role: input.admin ? 'admin' : 'member',
    ...(subject ? { sso_subject: subject } : {}),
  };
}

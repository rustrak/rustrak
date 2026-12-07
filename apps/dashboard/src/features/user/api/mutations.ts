/**
 * Writes about people and their access.
 *
 * The sign-in writes publish the user they are handed to the session store
 * themselves: the response already carries it, and a second `/auth/me` to
 * learn what we were just told is a round trip the login screen pays for.
 * No cookie handling anywhere: the request is same-origin, so the browser
 * stores the session cookie itself.
 */
import type {
  AcceptInvitation,
  CreateInvitation,
  CreateTeamUser,
  LoginRequest,
  RoleInput,
  SetAccess,
  SetProjectMember,
  UserRole,
} from '@rustrak/client';
import { mutationOptions } from '@tanstack/react-query';
import { allProjects } from '@/shared/api/keys';
import { accessQueries } from '@/shared/api/permissions';
import { orThrow } from '@/shared/api/query';
import { api } from '@/shared/api/rustrak';
import { session } from '@/shared/api/session';
import { userQueries } from './queries';

/** What a correct password led to: signed in, or waiting for a code. */
export type LoginOutcome = { twoFactorRequired: boolean };

export const userMutations = {
  /**
   * The server answers the same `unauthenticated` whether the email is
   * unknown, the password wrong or the account disabled; giving that one
   * deliberately vague sentence is the form's decision (`login-form.tsx`).
   */
  login: () =>
    mutationOptions({
      mutationFn: async (credentials: LoginRequest): Promise<LoginOutcome> => {
        const answer = await orThrow(api().auth.login({ body: credentials }));
        // 202: the password was right, and the session now waits for a code.
        if (!('user' in answer)) return { twoFactorRequired: true };
        session.set({ state: 'authenticated', user: answer.user });
        return { twoFactorRequired: false };
      },
    }),
  /** The second step of a password login: a TOTP or recovery code. */
  completeTwoFactorLogin: () =>
    mutationOptions({
      mutationFn: async (code: string) => {
        const { user } = await orThrow(
          api().auth.completeTwoFactorLogin({ body: { code } }),
        );
        session.set({ state: 'authenticated', user });
        return user;
      },
    }),
  /** A new secret for the authenticator app, kept server-side until enabled. */
  setupTwoFactor: () =>
    mutationOptions({
      mutationFn: (password: string) =>
        orThrow(api().auth.setupTwoFactor({ body: { password } })),
    }),
  /** Turn two-factor sign-in on; resolves to the recovery codes. */
  enableTwoFactor: () =>
    mutationOptions({
      mutationFn: async (code: string) =>
        (await orThrow(api().auth.enableTwoFactor({ body: { code } })))
          .recovery_codes,
      meta: { invalidates: [userQueries.twoFactor().queryKey] },
    }),
  /** New recovery codes in place of the old ones. */
  regenerateRecoveryCodes: () =>
    mutationOptions({
      mutationFn: async (password: string) =>
        (
          await orThrow(
            api().auth.regenerateRecoveryCodes({ body: { password } }),
          )
        ).recovery_codes,
      meta: { invalidates: [userQueries.twoFactor().queryKey] },
    }),
  /** Turn two-factor sign-in off, given the password. */
  disableTwoFactor: () =>
    mutationOptions({
      mutationFn: (password: string) =>
        orThrow(api().auth.disableTwoFactor({ body: { password } })),
      meta: { invalidates: [userQueries.twoFactor().queryKey] },
    }),
  /** An admin turns off someone's two-factor sign-in; their sessions end. */
  resetTwoFactor: () =>
    mutationOptions({
      mutationFn: (userId: number) =>
        orThrow(api().team.resetTwoFactor({ path: { user_id: userId } })),
      meta: { invalidates: [userQueries.team().queryKey] },
    }),
  /** Start OIDC login; resolves to the URL to send the browser to. */
  startSso: () =>
    mutationOptions({
      mutationFn: async () =>
        (await orThrow(api().auth.ssoStart())).authorization_url,
    }),
  /**
   * Link the pending SSO identity with the account's password, and its code
   * when it has two-factor sign-in, and sign in.
   */
  confirmSsoLink: () =>
    mutationOptions({
      mutationFn: async (body: {
        password: string;
        code?: string;
      }): Promise<LoginOutcome> => {
        const answer = await orThrow(api().auth.confirmSsoLink({ body }));
        // 202: the password was right; nothing is linked until the code is.
        if (!('user' in answer)) return { twoFactorRequired: true };
        session.set({ state: 'authenticated', user: answer.user });
        return { twoFactorRequired: false };
      },
      // No invalidation of `ssoLink`: the page reading it is on its way out,
      // and refetching the link it just consumed would swap the form for
      // "this link expired" under the reader.
    }),
  /**
   * The session this tab holds is dropped whether or not the request lands,
   * and a failed request is not reported: dropping it is not a claim that the
   * server session ended (the next guard asks and gets the truth), it is a
   * refusal to keep rendering the dashboard, the safer of the two failures on
   * a shared machine.
   */
  logout: () =>
    mutationOptions({
      mutationFn: async () => {
        try {
          await api().auth.logout();
        } finally {
          session.clear();
        }
      },
    }),
  /**
   * Accept an invitation by setting a password. The server signs the new
   * account in unless password login is disabled; then `signed_in` is false,
   * the user signs in through SSO, and the server has also ended any session
   * this browser had, so the store must not keep showing that other account.
   */
  acceptInvitation: () =>
    mutationOptions({
      mutationFn: async (input: AcceptInvitation) => {
        const accepted = await orThrow(
          api().auth.acceptInvitation({ body: input }),
        );
        if (accepted.signed_in) {
          session.set({ state: 'authenticated', user: accepted.user });
        } else {
          session.clear();
        }
        return accepted;
      },
      // The admin's list and roster, not the token's own view: the accept
      // page is standing on it, and the spent token would read as a dead link
      // over the "account created" screen.
      meta: {
        invalidates: [
          userQueries.invitations().queryKey,
          userQueries.team().queryKey,
        ],
      },
    }),
  /**
   * The reader's language and timezone. A field left out is left alone; a
   * field sent as `null` is cleared, back to "infer it from my browser".
   *
   * The updated user goes to the session store, which is not a query and so
   * not something `meta.invalidates` can reach: the row is only read at boot,
   * and without this `intl.reload()` would resolve straight back to the
   * language the reader just changed away from.
   */
  updatePreferences: () =>
    mutationOptions({
      mutationFn: async (preferences: {
        language?: string | null;
        timezone?: string | null;
        clock_24h?: boolean | null;
      }) => {
        const user = await orThrow(
          api().auth.updateCurrentUser({ body: preferences }),
        );
        session.set({ state: 'authenticated', user });
      },
    }),
  /** Replace the signed-in user's password, given the current one. */
  changePassword: () =>
    mutationOptions({
      mutationFn: (request: {
        current_password: string;
        new_password: string;
      }) => orThrow(api().auth.changePassword({ body: request })),
    }),
  /**
   * A user's global role. The server refuses to demote the last admin and
   * names `role` on what it can attribute, so the failure reaches the control.
   * The user is a variable: one mutation serves every row of the roster.
   */
  updateUserRole: () =>
    mutationOptions({
      mutationFn: ({ userId, role }: { userId: number; role: UserRole }) =>
        orThrow(
          api().team.updateRole({ path: { user_id: userId }, body: { role } }),
        ),
      meta: {
        invalidates: [userQueries.team().queryKey, accessQueries.root()],
      },
    }),
  /**
   * Create an account ahead of its first SSO sign-in. It has no password and
   * links to the first identity the provider signs in with that email.
   */
  createAhead: () =>
    mutationOptions({
      mutationFn: (body: CreateTeamUser) =>
        orThrow(api().team.createUser({ body })),
      // Every project's member candidates now include them.
      meta: { invalidates: [userQueries.team().queryKey, allProjects()] },
    }),
  /**
   * Remove a user from the instance; the server refuses yourself, the primary
   * user and the last admin. Their memberships go with them, in every project.
   */
  removeFromTeam: () =>
    mutationOptions({
      mutationFn: (userId: number) =>
        orThrow(api().team.deleteUser({ path: { user_id: userId } })),
      meta: { invalidates: [userQueries.team().queryKey, allProjects()] },
    }),
  /** Create a role; it opens on its own page next. */
  createRole: () =>
    mutationOptions({
      mutationFn: (body: RoleInput) => orThrow(api().roles.create({ body })),
      meta: { invalidates: [userQueries.roles().queryKey] },
    }),
  /** Replace a role's name, description and permissions. */
  updateRole: (id: number) =>
    mutationOptions({
      mutationFn: (body: RoleInput) =>
        orThrow(api().roles.update({ path: { id }, body })),
      meta: {
        invalidates: [userQueries.roles().queryKey, accessQueries.root()],
      },
    }),
  /** Delete a role nobody holds; a role in use comes back as a `conflict`. */
  deleteRole: () =>
    mutationOptions({
      mutationFn: (id: number) => orThrow(api().roles.delete({ path: { id } })),
      meta: { invalidates: [userQueries.roles().queryKey] },
    }),
  /** Replace every role a user holds. */
  setAssignments: (userId: number) =>
    mutationOptions({
      mutationFn: (body: SetAccess) =>
        orThrow(api().users.setAssignments({ path: { id: userId }, body })),
      meta: {
        invalidates: [
          userQueries.assignments(userId).queryKey,
          userQueries.roles().queryKey,
        ],
      },
    }),
  /** Replace the roles someone holds on a project; none removes them. */
  setProjectMember: (projectId: number) =>
    mutationOptions({
      mutationFn: (body: SetProjectMember) =>
        orThrow(
          api().members.upsert({ path: { project_id: projectId }, body }),
        ),
      meta: { invalidates: [userQueries.members(projectId).queryKey] },
    }),
  /** Takes someone's roles on a project away. */
  removeProjectMember: (projectId: number) =>
    mutationOptions({
      mutationFn: (userId: number) =>
        orThrow(
          api().members.remove({
            path: { project_id: projectId, user_id: userId },
          }),
        ),
      meta: { invalidates: [userQueries.members(projectId).queryKey] },
    }),
  /**
   * Invite an email with a role, optionally emailing the link. An address
   * that already has an account or an invite comes back as a `conflict`
   * naming `email`, for the email input.
   */
  invite: () =>
    mutationOptions({
      mutationFn: (input: CreateInvitation) =>
        orThrow(api().invitations.create({ body: input })),
      meta: { invalidates: [userQueries.invitations().queryKey] },
    }),
  /** Email an invitation's link again. */
  resendInvitation: () =>
    mutationOptions({
      mutationFn: (id: string) =>
        orThrow(api().invitations.resend({ path: { id } })),
      meta: { invalidates: [userQueries.invitations().queryKey] },
    }),
  /** The id is a variable: one mutation serves every pending row. */
  revokeInvitation: () =>
    mutationOptions({
      mutationFn: (id: string) =>
        orThrow(api().invitations.revoke({ path: { id } })),
      meta: { invalidates: [userQueries.invitationsRoot()] },
    }),
};

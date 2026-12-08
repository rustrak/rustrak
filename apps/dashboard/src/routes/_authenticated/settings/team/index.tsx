import {
  Button,
  Dialog,
  NewIcon,
  SettingSection,
  SettingsEmpty,
  SettingsHeader,
  SettingsListSkeleton,
  TeamIcon,
} from '@rustrak/ui';
import { noop, useQuery, useSuspenseQuery } from '@tanstack/react-query';
import { createFileRoute } from '@tanstack/react-router';
import { useState } from 'react';
import { projectQueries } from '@/features/project/api/queries';
import { userQueries } from '@/features/user/api/queries';
import { offersAccountsAhead } from '@/features/user/model/sso';
import { CreateAccountForm } from '@/features/user/ui/components/create-account-form';
import { InviteForm } from '@/features/user/ui/components/invite-form';
import { PendingInvitations } from '@/features/user/ui/components/pending-invitations';
import { TeamMembersList } from '@/features/user/ui/components/team-members-list';
import { accessQueries, startIfAllowed } from '@/shared/api/permissions';
import { useTranslations } from '@/shared/i18n/use-translations';
import { PageLoading } from '@/shared/ui/components/page-loading';
import { usePermissions } from '@/shared/ui/hooks/use-permissions';
import { useSessionUser } from '@/shared/ui/hooks/use-session-user';

export const Route = createFileRoute('/_authenticated/settings/team/')({
  /**
   * Each read is started only for who may make it.
   *
   * Not an optimisation: anyone else gets a 403, and loading them anyway would
   * put "we could not load the team" underneath the "you are not authorised"
   * panel that already explains why.
   */
  loader: ({ context: { queryClient } }) => {
    startIfAllowed(
      queryClient,
      (p) => p.can('users', 'read'),
      () => void queryClient.query(userQueries.team()).catch(noop),
    );
    startIfAllowed(
      queryClient,
      (p) => p.can('invitations', 'read'),
      () => {
        void queryClient.query(userQueries.invitations()).catch(noop);
        void queryClient.query(userQueries.emailStatus()).catch(noop);
      },
    );
    startIfAllowed(
      queryClient,
      (p) => p.can('users', 'create'),
      () => void queryClient.query(userQueries.ssoConfig()).catch(noop),
    );
  },
  pendingComponent: TeamLoading,
  component: TeamPage,
});

function TeamPage() {
  const t = useTranslations('settings');
  const tUser = useTranslations('user');
  const user = useSessionUser();
  const permissions = usePermissions();

  const [inviting, setInviting] = useState(false);
  const [creating, setCreating] = useState(false);
  const canInvite = permissions.can('invitations', 'create');
  const canCreate = permissions.can('users', 'create');
  // Not suspended: without an answer the page simply does not offer it.
  const { data: sso } = useQuery({
    ...userQueries.ssoConfig(),
    enabled: canCreate,
  });
  const providerName = offersAccountsAhead(sso, canCreate)
    ? sso?.provider_name
    : null;
  const canReadUsers = permissions.can('users', 'read');
  const canSeeInvitations = permissions.can('invitations', 'read');

  const heading = (
    <>
      <title>{t('team.meta.title')}</title>
      <SettingsHeader
        title={t('team.title')}
        description={t('team.subtitle')}
        actions={
          canInvite || providerName ? (
            <div className="flex items-center gap-2">
              {providerName ? (
                <Button variant="secondary" onClick={() => setCreating(true)}>
                  {tUser('createAccount.open')}
                </Button>
              ) : null}
              {canInvite ? (
                <Button
                  variant="primary"
                  icon={NewIcon}
                  onClick={() => setInviting(true)}
                >
                  {tUser('invite.submit')}
                </Button>
              ) : null}
            </div>
          ) : null
        }
      />
      <Dialog open={creating} onOpenChange={setCreating} size="sm">
        {providerName && creating ? (
          <CreateAccountForm
            isOwner={permissions.isOwner}
            providerName={providerName}
            onDone={() => setCreating(false)}
          />
        ) : null}
      </Dialog>
    </>
  );

  // This page is the roster and the invitations.
  if (!canReadUsers && !canSeeInvitations) {
    return (
      <>
        {heading}
        <div className="overflow-hidden rounded-2xl border border-border-subtle bg-surface">
          <SettingsEmpty
            icon={<TeamIcon size="2xl" />}
            title={t('notAuthorized')}
            description={t('team.notAuthorizedDescription')}
          />
        </div>
      </>
    );
  }

  return (
    <>
      {heading}
      <TeamAccess
        canReadUsers={canReadUsers}
        currentUserId={user.id}
        isOwner={permissions.isOwner}
        canDelete={permissions.can('users', 'delete')}
        canUpdate={permissions.can('users', 'update')}
        canInvite={canInvite}
        inviting={inviting}
        onInvitingChange={setInviting}
        canSeeInvitations={canSeeInvitations}
        canReadRoles={permissions.can('roles', 'read')}
      />
    </>
  );
}

/** The people and the invitations, each for who may read it. */
function TeamAccess({
  canReadUsers,
  currentUserId,
  isOwner,
  canDelete,
  canUpdate,
  canInvite,
  canSeeInvitations,
  canReadRoles,
  inviting,
  onInvitingChange,
}: {
  canReadUsers: boolean;
  inviting: boolean;
  onInvitingChange: (open: boolean) => void;
  currentUserId: number;
  isOwner: boolean;
  canDelete: boolean;
  canUpdate: boolean;
  canInvite: boolean;
  canSeeInvitations: boolean;
  canReadRoles: boolean;
}) {
  // Not suspended: an unreadable status reads as "cannot send", not as a
  // failed page.
  const { data: emailStatus } = useQuery({
    ...userQueries.emailStatus(),
    enabled: canSeeInvitations,
  });
  const emailAvailable = emailStatus?.available === true;
  const roles = useQuery({ ...userQueries.roles(), enabled: canReadRoles });
  const catalog = useQuery({ ...accessQueries.catalog(), enabled: inviting });
  const projects = useQuery({
    ...projectQueries.picker(),
    enabled: inviting,
  });

  return (
    <>
      <Dialog open={inviting} onOpenChange={onInvitingChange} size="sm">
        {canInvite && inviting ? (
          <InviteForm
            emailAvailable={emailAvailable}
            isOwner={isOwner}
            roles={roles.data ?? null}
            catalog={catalog.data?.resources ?? []}
            projects={projects.data?.items ?? []}
            onDone={() => onInvitingChange(false)}
          />
        ) : null}
      </Dialog>
      {canReadUsers ? (
        <TeamRoster
          currentUserId={currentUserId}
          isOwner={isOwner}
          canDelete={canDelete}
          canUpdate={canUpdate}
        />
      ) : null}
      {canSeeInvitations ? (
        <Invitations emailAvailable={emailAvailable} />
      ) : null}
    </>
  );
}

/** Separate so the roster is only read by who may read it. */
function TeamRoster({
  currentUserId,
  isOwner,
  canDelete,
  canUpdate,
}: {
  currentUserId: number;
  isOwner: boolean;
  canDelete: boolean;
  canUpdate: boolean;
}) {
  const { data: members } = useSuspenseQuery(userQueries.team());
  return (
    <TeamMembersList
      members={members}
      currentUserId={currentUserId}
      isOwner={isOwner}
      canDelete={canDelete}
      canUpdate={canUpdate}
    />
  );
}

function Invitations({ emailAvailable }: { emailAvailable: boolean }) {
  const { data: invitations } = useSuspenseQuery(userQueries.invitations());
  return (
    <PendingInvitations
      invitations={invitations.filter((i) => i.status === 'pending')}
      emailAvailable={emailAvailable}
    />
  );
}

/** The wait for whichever of the two the reader may read. */
function TeamLoading() {
  const t = useTranslations('settings');
  const tUser = useTranslations('user');
  return (
    <PageLoading>
      <title>{t('team.meta.title')}</title>
      <SettingsHeader
        title={t('team.title')}
        description={t('team.subtitle')}
      />
      <SettingSection
        title={tUser('membersList.title')}
        description={tUser('membersList.description')}
      >
        <SettingsListSkeleton />
      </SettingSection>
    </PageLoading>
  );
}

import { SettingRow, SettingSection, SettingsHeader } from '@rustrak/ui';
import { noop } from '@tanstack/react-query';
import { createFileRoute } from '@tanstack/react-router';
import { userQueries } from '@/features/user/api/queries';
import { ChangePasswordDialog } from '@/features/user/ui/components/change-password-dialog';
import { TwoFactorSettings } from '@/features/user/ui/components/two-factor-settings';
import { useTranslations } from '@/shared/i18n/use-translations';
import { useSessionUser } from '@/shared/ui/hooks/use-session-user';

export const Route = createFileRoute('/_authenticated/settings/profile')({
  loader: ({ context: { queryClient } }) => {
    void queryClient.query(userQueries.twoFactor()).catch(noop);
  },
  component: ProfilePage,
});

/** Who the reader is here, and how they sign in. */
function ProfilePage() {
  const t = useTranslations('settings');
  const tUser = useTranslations('user');
  const user = useSessionUser();

  return (
    <>
      <title>{`${t('profile.title')} | Rustrak`}</title>
      <SettingsHeader
        title={t('profile.title')}
        description={t('profile.subtitle')}
      />

      <SettingSection title={t('account.profile')}>
        <SettingRow title={t('account.email')}>
          <p className="text-value text-fg">{user.email}</p>
        </SettingRow>
        <SettingRow title={t('account.role')}>
          <p className="text-value text-fg">
            {user.is_admin ? tUser('roles.admin') : tUser('roles.member')}
          </p>
        </SettingRow>
        {user.has_password ? (
          <>
            <SettingRow title={t('account.password.title')}>
              <ChangePasswordDialog />
            </SettingRow>
            <TwoFactorSettings />
          </>
        ) : (
          // Both ask for the current password, which this account has none of.
          <SettingRow
            title={t('account.ssoOnly.title')}
            description={t('account.ssoOnly.description')}
          >
            <p className="text-value text-fg">SSO</p>
          </SettingRow>
        )}
      </SettingSection>
    </>
  );
}

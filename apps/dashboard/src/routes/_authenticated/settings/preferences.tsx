import { SettingRow, SettingSection, SettingsHeader } from '@rustrak/ui';
import { createFileRoute } from '@tanstack/react-router';
import { ClockSelector } from '@/features/user/ui/components/clock-selector';
import { LanguageSelector } from '@/features/user/ui/components/language-selector';
import { TimeZoneSelector } from '@/features/user/ui/components/time-zone-selector';
import { useTranslations } from '@/shared/i18n/use-translations';
import { ThemeSelector } from '@/shared/ui/components/theme-selector';

export const Route = createFileRoute('/_authenticated/settings/preferences')({
  component: PreferencesPage,
});

/**
 * How Rustrak reads to the reader: language, time zone and clock, saved on
 * the account, and the theme, kept on this device.
 */
function PreferencesPage() {
  const t = useTranslations('settings');

  return (
    <>
      <title>{`${t('preferences.title')} | Rustrak`}</title>
      <SettingsHeader
        title={t('preferences.title')}
        description={t('preferences.subtitle')}
      />

      <SettingSection title={t('account.regional')}>
        <LanguageSelector />
        <TimeZoneSelector />
        <ClockSelector />
      </SettingSection>

      <SettingSection title={t('preferences.display')}>
        <SettingRow
          title={t('preferences.theme')}
          description={t('preferences.themeDescription')}
        >
          <ThemeSelector />
        </SettingRow>
      </SettingSection>
    </>
  );
}

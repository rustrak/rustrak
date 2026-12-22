import {
  SettingRow,
  SettingSection,
  SettingsHeader,
  SettingsListSkeleton,
  Skeleton,
} from '@rustrak/ui';
import { noop, useQuery, useSuspenseQuery } from '@tanstack/react-query';
import { createFileRoute } from '@tanstack/react-router';
import { projectQueries } from '@/features/project/api/queries';
import { RateLimitSettings } from '@/features/project/ui/components/general-settings-form/rate-limit-settings';
import { PrivacySettings } from '@/features/project/ui/components/privacy-settings';
import { ProductsSettings } from '@/features/project/ui/components/products-settings';
import { ReplayIssuesSettings } from '@/features/project/ui/components/replay-issues-settings';
import { ScrubbingRulesSettings } from '@/features/project/ui/components/scrubbing-rules/scrubbing-rules-settings';
import { useTranslations } from '@/shared/i18n/use-translations';
import { PageLoading } from '@/shared/ui/components/page-loading';
import { usePermissions } from '@/shared/ui/hooks/use-permissions';

export const Route = createFileRoute(
  '/_authenticated/projects/$id/settings/data',
)({
  // The project is the layout's; the server's limits are only a placeholder.
  loader: ({ context: { queryClient } }) => {
    void queryClient.query(projectQueries.rateLimits()).catch(noop);
  },
  pendingComponent: DataSettingsLoading,
  component: DataSettingsPage,
});

/**
 * The project's control over its ingest: which kinds of data it keeps, and
 * how much of it per minute and hour. Both answer "what lands in this
 * project", so they are one page.
 */
function DataSettingsPage() {
  const t = useTranslations('settings');
  const { id } = Route.useParams();
  const { data: project } = useSuspenseQuery(projectQueries.detail(id));
  const rateLimits = useQuery(projectQueries.rateLimits());
  const readOnly = !usePermissions().can('project', 'update', project.id);

  return (
    <>
      <title>{`${t('data.title')} | Rustrak`}</title>
      <SettingsHeader
        title={t('data.title')}
        description={t('data.subtitle')}
      />

      {/* Keyed: its state seeds once, and the next project must not inherit
          this one's switches. */}
      <ProductsSettings
        key={project.id}
        project={project}
        readOnly={readOnly}
      />

      <ReplayIssuesSettings
        key={project.id}
        project={project}
        readOnly={readOnly}
      />

      <RateLimitSettings
        project={project}
        // A failure here costs only the placeholder, not the page.
        serverLimits={rateLimits.data ?? null}
        readOnly={readOnly}
      />

      <PrivacySettings key={project.id} project={project} readOnly={readOnly} />

      <ScrubbingRulesSettings
        key={`rules-${project.id}`}
        project={project}
        readOnly={readOnly}
      />
    </>
  );
}

function DataSettingsLoading() {
  const t = useTranslations('settings');
  const tLimits = useTranslations('projects.rateLimits');
  const tPrivacy = useTranslations('projects.privacy');
  const tRules = useTranslations('projects.scrubbingRules');
  return (
    <PageLoading>
      <title>{`${t('data.title')} | Rustrak`}</title>
      <SettingsHeader
        title={t('data.title')}
        description={t('data.subtitle')}
      />
      <SettingSection
        title={t('products.title')}
        description={t('products.note')}
      >
        <SettingsListSkeleton />
      </SettingSection>
      <SettingSection
        title={t('replayIssues.title')}
        description={t('replayIssues.note')}
      >
        <SettingsListSkeleton />
      </SettingSection>
      <SettingSection
        title={tLimits('title')}
        description={tLimits('description')}
      >
        {[tLimits('perMinute'), tLimits('perHour')].map((title) => (
          <SettingRow
            key={title}
            title={title}
            description={tLimits('limitDescription')}
          >
            <Skeleton className="h-9 w-full rounded-lg" />
          </SettingRow>
        ))}
      </SettingSection>
      <SettingSection title={tPrivacy('title')}>
        <SettingRow
          title={tPrivacy('scrub_data.label')}
          description={tPrivacy('scrub_data.description')}
        >
          <div className="flex justify-end">
            <Skeleton className="h-4.5 w-8 rounded-full" />
          </div>
        </SettingRow>
      </SettingSection>
      <SettingSection
        title={tRules('title')}
        description={tRules('description')}
      >
        <SettingsListSkeleton rows={2} />
      </SettingSection>
    </PageLoading>
  );
}

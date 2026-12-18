import type { ProjectResponse } from '@rustrak/client';
import { SettingRow, SettingSection, Switch } from '@rustrak/ui';
import { useMutation } from '@tanstack/react-query';
import { useId } from 'react';
import { projectMutations } from '@/features/project/api/mutations';
import { useTranslations } from '@/shared/i18n/use-translations';
import { useToastFailure } from '@/shared/ui/hooks/use-toast-failure';

/**
 * Which problems found in a replay open an issue. Saved on the switch, like
 * the products above it.
 */
export function ReplayIssuesSettings({
  project,
  readOnly,
}: {
  project: ProjectResponse;
  /** Without `project:update`: shown, not changeable. */
  readOnly: boolean;
}) {
  const t = useTranslations('settings.replayIssues');
  return (
    <SettingSection title={t('title')} description={t('note')}>
      <IssueSwitch
        project={project}
        field="replay_rage_click_issues"
        title={t('rageClicks')}
        description={t('rageClicksNote')}
        readOnly={readOnly}
      />
      <IssueSwitch
        project={project}
        field="replay_hydration_error_issues"
        title={t('hydrationErrors')}
        description={t('hydrationErrorsNote')}
        readOnly={readOnly}
      />
    </SettingSection>
  );
}

function IssueSwitch({
  project,
  field,
  title,
  description,
  readOnly,
}: {
  project: ProjectResponse;
  field: 'replay_rage_click_issues' | 'replay_hydration_error_issues';
  title: string;
  description: string;
  readOnly: boolean;
}) {
  const t = useTranslations('settings.replayIssues');
  const toastFailure = useToastFailure();
  const id = useId();
  const update = useMutation(projectMutations.update(project.id));
  // The project is the truth; only a choice still saving shows before it.
  const on = update.isPending
    ? (update.variables[field] ?? project[field])
    : project[field];

  return (
    <SettingRow title={title} description={description} htmlFor={id}>
      <div className="flex justify-end">
        <Switch
          id={id}
          checked={on}
          disabled={readOnly || update.isPending}
          onCheckedChange={(next) =>
            update.mutate(
              { [field]: next },
              { onError: (error) => toastFailure(t('saveFailed'), error) },
            )
          }
        />
      </div>
    </SettingRow>
  );
}

import type { AlertRuleResponse, CodeMapping } from '@rustrak/client';
import {
  Button,
  CloseIcon,
  ExternalLinkIcon,
  Input,
  NewIcon,
  RefreshIcon,
  Select,
  SelectItem,
  SettingRow,
  SettingSection,
  SettingsListItem,
  Switch,
} from '@rustrak/ui';
import { useMutation, useQuery } from '@tanstack/react-query';
import { useState } from 'react';
import { repositoryMutations } from '@/features/repository/api/mutations';
import { repositoryQueries } from '@/features/repository/api/queries';
import { savableMappings } from '@/features/repository/lib/code-mappings';
import {
  type Choice,
  type Provider,
  providerName,
  type Repository,
  repositoryId,
} from '@/features/repository/model/provider';
import { IssueTemplateFields } from '@/features/repository/ui/components/issue-template-fields';
import type { ApiError } from '@/shared/api/query';
import { useRelativeTime } from '@/shared/i18n/use-now';
import { useTranslations } from '@/shared/i18n/use-translations';
import { describeError } from '@/shared/lib/error-copy';
import {
  conditionsFromForm,
  formFromConditions,
} from '@/shared/lib/rule-conditions';
import { ConditionFilters } from '@/shared/ui/components/condition-filters';
import { GitHubMark } from '@/shared/ui/components/github-mark';
import { GitLabMark } from '@/shared/ui/components/gitlab-mark';
import { Link } from '@/shared/ui/components/link';
import { usePermissions } from '@/shared/ui/hooks/use-permissions';
import { useToastFailure } from '@/shared/ui/hooks/use-toast-failure';

interface RepositorySettingsProps {
  provider: Provider;
  projectId: number;
  projectSlug: string;
  repository: Repository | null;
  /** Without repository update access: shown, not changeable. */
  readOnly?: boolean;
}

interface RepositoryChanges {
  repo?: Choice;
  code_mappings?: CodeMapping[];
  auto_create_issues?: boolean;
  auto_create_conditions?: AlertRuleResponse['conditions'];
  issue_template?: Repository['issue_template'];
}

/** What to save: the changes, and the stored value for all the rest. */
function withChanges(
  repository: Repository | null,
  changes: RepositoryChanges,
) {
  return {
    repositoryId: changes.repo
      ? repositoryId(changes.repo)
      : repository
        ? repositoryId(repository)
        : 0,
    repo_full_name: changes.repo?.full_name ?? repository?.repo_full_name ?? '',
    code_mappings: changes.code_mappings ?? repository?.code_mappings,
    auto_create_issues:
      changes.auto_create_issues ?? repository?.auto_create_issues,
    auto_create_conditions:
      changes.auto_create_conditions ?? repository?.auto_create_conditions,
    issue_template: changes.issue_template ?? repository?.issue_template,
  };
}

function CodeownersStatus({ repository }: { repository: Repository }) {
  const t = useTranslations('github');
  const relativeTime = useRelativeTime();
  return (
    <span className="text-hint text-fg-meta">
      {repository.codeowners_synced_at
        ? t('repository.codeownersStatus', {
            count: repository.codeowners_rules ?? 0,
            when: relativeTime(new Date(repository.codeowners_synced_at)),
          })
        : t('repository.codeownersNever')}
    </span>
  );
}

/** Why the repositories cannot be listed, and where to fix it. */
function Unavailable({
  provider,
  error,
}: {
  provider: Provider;
  /** Absent when the provider is not connected at all. */
  error?: ApiError['error'];
}) {
  const t = useTranslations('github');
  const tAll = useTranslations();
  return (
    <div className="mb-4 flex flex-col gap-1.5 rounded-2xl border border-dashed border-border-subtle bg-surface px-5 py-4">
      <p className="text-value font-medium text-fg">
        {t('repository.unavailable', { provider: providerName[provider] })}
      </p>
      <p className="text-meta text-fg-subtle">
        {error
          ? describeError(error, tAll)
          : t('repository.disconnected', { provider: providerName[provider] })}
      </p>
      <Link
        href="/settings/integrations"
        className="inline-flex items-center gap-1 text-meta text-fg-brand hover:underline"
      >
        {t('repository.goToIntegrations')}
        <ExternalLinkIcon size="sm" />
      </Link>
    </div>
  );
}

/** The linked repository and the picker that changes it. */
function RepositorySection({
  provider,
  repository,
  choices,
  disabled,
  onChoose,
}: {
  provider: Provider;
  repository: Repository | null;
  choices: Choice[];
  disabled: boolean;
  onChoose: (repo: Choice) => void;
}) {
  const t = useTranslations('github');
  const Mark = provider === 'gitlab' ? GitLabMark : GitHubMark;
  // Changes the linked repository, or picks the first one.
  const picker = (
    <Select
      id="github-repository"
      aria-label={t('repository.repository')}
      // The full name is what the box shows, so no `items` map is needed.
      value={repository?.repo_full_name ?? null}
      onValueChange={(value) => {
        const repo = choices.find((r) => r.full_name === value);
        if (repo) onChoose(repo);
      }}
      disabled={disabled || choices.length === 0}
      placeholder={
        choices.length === 0
          ? t('repository.noRepositories')
          : t('repository.choose')
      }
    >
      {choices.map((repo) => (
        <SelectItem key={repo.full_name} value={repo.full_name}>
          {repo.full_name}
        </SelectItem>
      ))}
    </Select>
  );

  return (
    <SettingSection title={t('repository.section')}>
      {/* The linked repository as a row of its own, the picker beside it
          to change it; before one is chosen, the picker is the row. */}
      {repository ? (
        <SettingsListItem
          leading={
            <span className="flex size-8 items-center justify-center rounded-lg border border-border-subtle text-fg-secondary">
              <Mark className="size-4" />
            </span>
          }
          title={
            <span className="font-mono text-mono">
              {repository.repo_full_name}
            </span>
          }
          description={
            <a
              href={repository.html_url}
              target="_blank"
              rel="noreferrer"
              className="inline-flex items-center gap-1 hover:text-fg"
            >
              {t('repository.openOnGitHub', {
                provider: providerName[provider],
                branch: repository.default_branch,
              })}
              <ExternalLinkIcon size="sm" />
            </a>
          }
          actions={<div className="w-56">{picker}</div>}
        />
      ) : (
        <SettingRow
          title={t('repository.repository')}
          description={t('repository.repositoryDescription')}
          htmlFor="github-repository"
        >
          {picker}
        </SettingRow>
      )}
    </SettingSection>
  );
}

/** What Rustrak does with the repository's issues, commits and owners. */
function IssuesSection({
  provider,
  projectSlug,
  repository,
  disabled,
  onSave,
  onSyncCodeowners,
}: {
  provider: Provider;
  projectSlug: string;
  repository: Repository;
  disabled: boolean;
  onSave: (changes: RepositoryChanges) => void;
  onSyncCodeowners: () => void;
}) {
  const t = useTranslations('github');
  return (
    <SettingSection title={t('repository.issues')}>
      <SettingRow
        title={t('repository.autoCreate', {
          provider: providerName[provider],
        })}
        description={t('repository.autoCreateDescription', {
          provider: providerName[provider],
        })}
        htmlFor="github-auto-create"
      >
        <Switch
          id="github-auto-create"
          checked={repository.auto_create_issues}
          disabled={disabled}
          onCheckedChange={(checked) => onSave({ auto_create_issues: checked })}
        />
      </SettingRow>
      {repository.auto_create_issues && (
        <SettingRow
          title={t('repository.autoCreateFilters')}
          description={t('repository.autoCreateFiltersDescription')}
        >
          <AutoCreateFilters
            saved={repository.auto_create_conditions}
            disabled={disabled}
            onSave={(auto_create_conditions) =>
              onSave({ auto_create_conditions })
            }
          />
        </SettingRow>
      )}
      <SettingRow
        title={t('repository.fixes')}
        description={t('repository.fixesDescription')}
      >
        <code className="rounded-md bg-surface-chip px-2 py-1 font-mono text-mono text-fg">
          Fixes {projectSlug.toUpperCase()}-123
        </code>
      </SettingRow>
      <SettingRow
        title={t('repository.codeowners')}
        description={t('repository.codeownersDescription')}
      >
        <div className="flex items-center gap-3">
          <Button
            size="sm"
            icon={RefreshIcon}
            disabled={disabled}
            onClick={onSyncCodeowners}
          >
            {t('repository.codeownersSync')}
          </Button>
          <CodeownersStatus repository={repository} />
        </div>
      </SettingRow>
    </SettingSection>
  );
}

/**
 * A project's repository, and what follows from it. Only the first row shows
 * until a repository is chosen: everything after it needs one.
 */
export function RepositorySettings({
  provider,
  projectId,
  projectSlug,
  repository,
  readOnly = false,
}: RepositorySettingsProps) {
  const t = useTranslations('github');
  const toastFailure = useToastFailure();
  // Listing repositories requires the same permission as choosing one.
  const canReadConnection = usePermissions().can(
    provider === 'github' ? 'github-app' : 'gitlab',
    'read',
  );
  const repositories = useQuery({
    ...repositoryQueries(provider).repositories(projectId, canReadConnection),
    enabled: !readOnly,
  });
  const failed = (failure: string) => (error: ApiError) =>
    toastFailure(failure, error);
  const setRepository = useMutation({
    ...repositoryMutations(provider).setRepository(projectId),
    onError: failed(t('repository.saveFailed')),
  });
  const removeRepository = useMutation({
    ...repositoryMutations(provider).removeRepository(projectId),
    onError: failed(t('repository.saveFailed')),
  });
  const syncCodeowners = useMutation({
    ...repositoryMutations(provider).syncCodeowners(projectId),
    onError: failed(t('repository.codeownersFailed')),
  });
  // Pending until the saved values are back on screen: a draft keyed on them
  // would otherwise drop edits made between.
  // Read-only rides on the same flag: every control already waits on it.
  const isPending =
    readOnly ||
    setRepository.isPending ||
    removeRepository.isPending ||
    syncCodeowners.isPending;

  const save = (changes: RepositoryChanges) =>
    setRepository.mutate(withChanges(repository, changes));

  // Without the list the page still works for a repository already chosen:
  // A provider being unreachable for a moment must not hide its settings.
  const unavailable = (repositories.isError || repositories.data === null) && (
    <Unavailable provider={provider} error={repositories.error?.error} />
  );
  if (unavailable && !repository) return unavailable;

  return (
    <>
      {unavailable}
      <RepositorySection
        provider={provider}
        repository={repository}
        choices={repositories.data ?? []}
        disabled={isPending}
        onChoose={(repo) => save({ repo })}
      />

      {repository && (
        <>
          <SettingSection
            title={t('repository.mappings')}
            description={t('repository.mappingsDescription')}
          >
            <PathMappings
              // A new key per saved value starts the draft again from it,
              // so what the server kept (empty rows dropped) is what shows.
              key={JSON.stringify(repository.code_mappings)}
              saved={repository.code_mappings}
              disabled={isPending}
              onSave={(code_mappings) => save({ code_mappings })}
            />
          </SettingSection>

          <IssuesSection
            provider={provider}
            projectSlug={projectSlug}
            repository={repository}
            disabled={isPending}
            onSave={save}
            onSyncCodeowners={() => syncCodeowners.mutate()}
          />

          <SettingSection
            title={t('template.section', { provider: providerName[provider] })}
            description={t('template.projectDescription')}
          >
            <IssueTemplateFields
              provider={provider}
              key={JSON.stringify(repository.issue_template)}
              saved={repository.issue_template}
              disabled={isPending}
              onSave={(issue_template) => save({ issue_template })}
            />
          </SettingSection>

          <SettingSection title={t('repository.danger')} destructive>
            <SettingRow
              title={t('repository.disconnect')}
              description={t('repository.disconnectDescription', {
                provider: providerName[provider],
              })}
            >
              <Button
                variant="danger"
                disabled={isPending}
                onClick={() => removeRepository.mutate()}
              >
                {t('repository.disconnect')}
              </Button>
            </SettingRow>
          </SettingSection>
        </>
      )}
    </>
  );
}

/** The path mapping rows, edited locally and saved together. */
function PathMappings({
  saved,
  disabled,
  onSave,
}: {
  saved: CodeMapping[];
  disabled: boolean;
  onSave: (mappings: CodeMapping[]) => void;
}) {
  const t = useTranslations('github');
  // A draft of `saved`, not a copy to keep in step: the parent keys this
  // component on `saved`, so a new saved value starts a new draft.
  // react-doctor-disable-next-line react-doctor/no-derived-useState
  const [mappings, setMappings] = useState<CodeMapping[]>(saved);
  const changed = JSON.stringify(mappings) !== JSON.stringify(saved);
  const update = (index: number, change: Partial<CodeMapping>) =>
    setMappings(
      mappings.map((m, i) => (i === index ? { ...m, ...change } : m)),
    );

  return (
    <>
      {mappings.map((mapping, index) => (
        // Rows are controlled inputs with no identity of their own; the
        // position is the row, and removing one re-renders from state.
        // react-doctor-disable-next-line react-doctor/no-array-index-as-key
        <div
          key={index}
          className="flex items-center gap-2 border-b border-border-divider px-5 py-3"
        >
          <Input
            size="sm"
            value={mapping.stack_root}
            placeholder="/app/"
            aria-label={t('repository.stackRoot')}
            className="font-mono text-mono"
            boxClassName="flex-1"
            disabled={disabled}
            onChange={(e) => update(index, { stack_root: e.target.value })}
          />
          <span aria-hidden="true" className="text-fg-meta">
            →
          </span>
          <Input
            size="sm"
            value={mapping.source_root}
            placeholder="src/"
            aria-label={t('repository.sourceRoot')}
            className="font-mono text-mono"
            boxClassName="flex-1"
            disabled={disabled}
            onChange={(e) => update(index, { source_root: e.target.value })}
          />
          <Button
            variant="ghost"
            size="sm"
            icon={CloseIcon}
            aria-label={t('repository.removeMapping')}
            disabled={disabled}
            onClick={() => setMappings(mappings.filter((_, i) => i !== index))}
          />
        </div>
      ))}
      <div className="flex items-center justify-between gap-2 px-5 py-3">
        <Button
          variant="ghost"
          size="sm"
          icon={NewIcon}
          disabled={disabled}
          onClick={() =>
            setMappings([...mappings, { stack_root: '', source_root: '' }])
          }
        >
          {t('repository.addMapping')}
        </Button>
        {changed && (
          <Button
            variant="primary"
            size="sm"
            disabled={disabled}
            onClick={() => onSave(savableMappings(mappings))}
          >
            {t('save')}
          </Button>
        )}
      </div>
    </>
  );
}

/** The automatic issues' filters, edited locally and saved together. */
function AutoCreateFilters({
  saved,
  disabled,
  onSave,
}: {
  saved: AlertRuleResponse['conditions'];
  disabled: boolean;
  onSave: (conditions: AlertRuleResponse['conditions']) => void;
}) {
  const t = useTranslations('github');
  const [filters, setFilters] = useState(() => formFromConditions(saved));
  const conditions = conditionsFromForm({
    alert_types: ['new_issue'],
    ...filters,
  });
  const changed =
    JSON.stringify(conditions) !==
    JSON.stringify(
      conditionsFromForm({
        alert_types: ['new_issue'],
        ...formFromConditions(saved),
      }),
    );

  return (
    <div className="flex flex-col gap-3">
      <ConditionFilters
        value={filters}
        onChange={setFilters}
        showMinEvents
        disabled={disabled}
      />
      {changed && (
        <div className="flex justify-end">
          <Button
            variant="primary"
            size="sm"
            disabled={disabled}
            onClick={() => onSave(conditions)}
          >
            {t('save')}
          </Button>
        </div>
      )}
    </div>
  );
}

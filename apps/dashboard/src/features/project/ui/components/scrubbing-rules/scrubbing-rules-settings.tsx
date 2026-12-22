import type { ProjectResponse } from '@rustrak/client';
import {
  Button,
  confirm,
  DeleteIcon,
  EditIcon,
  NewIcon,
  SettingSection,
  SettingsEmpty,
  SettingsListItem,
  Tooltip,
} from '@rustrak/ui';
import { useMutation } from '@tanstack/react-query';
import { useState } from 'react';
import { toast } from 'sonner';
import { projectMutations } from '@/features/project/api/mutations';
import {
  type EditableRule,
  type Fault,
  faultOf,
  readRules,
  type ScrubbingRule,
  writeRules,
} from '@/features/project/model/scrubbing-rules';
import type { ApiError } from '@/shared/api/query';
import { useTranslations } from '@/shared/i18n/use-translations';
import { useToastFailure } from '@/shared/ui/hooks/use-toast-failure';
import { ScrubbingRuleDialog } from './scrubbing-rule-dialog';

/**
 * Sentry's Advanced Data Scrubbing: the project's own rules, each a method,
 * a type of data and a selector, listed, added, changed and removed. Each
 * change saves the whole list, as Sentry's does.
 */
export function ScrubbingRulesSettings({
  project,
  readOnly = false,
}: {
  project: ProjectResponse;
  /** Without `project:update`: listed, not changeable. */
  readOnly?: boolean;
}) {
  const t = useTranslations('projects.scrubbingRules');
  const toastFailure = useToastFailure();
  const update = useMutation(projectMutations.update(project.id));
  const rules = readRules(project.relay_pii_config);
  // The rule open in the dialog: its index, or `null` for a new one.
  const [editing, setEditing] = useState<number | null>();

  const save = (next: ScrubbingRule[]) =>
    update.mutateAsync({
      relay_pii_config: writeRules(next, project.relay_pii_config),
    });

  const saveRule =
    (index: number | null) =>
    async (rule: EditableRule): Promise<Fault | string | undefined> => {
      const next =
        index === null
          ? [...rules, rule]
          : rules.map((r, i) => (i === index ? rule : r));
      try {
        await save(next);
      } catch (error) {
        const message = (error as ApiError).error?.message ?? String(error);
        return faultOf(message) ?? message;
      }
      toast.success(t(index === null ? 'added' : 'updated'));
      setEditing(undefined);
      return undefined;
    };

  const remove = async (index: number) => {
    const ok = await confirm({
      title: t('deleteDialog.title'),
      description: t('deleteDialog.description'),
      tone: 'danger',
      confirmLabel: t('deleteDialog.confirm'),
      cancelLabel: t('deleteDialog.cancel'),
    });
    if (!ok) return;
    try {
      await save(rules.filter((_, i) => i !== index));
      toast.success(t('deleted'));
    } catch (error) {
      toastFailure(t('saveFailed'), error as ApiError);
    }
  };

  const editingRule =
    editing === null || editing === undefined ? undefined : rules[editing];

  return (
    <SettingSection
      title={t('title')}
      description={t('description')}
      actions={
        readOnly ? null : (
          <Button
            size="sm"
            icon={NewIcon}
            // A rule added now would be saved over a list still being written.
            disabled={update.isPending}
            onClick={() => setEditing(null)}
          >
            {t('add')}
          </Button>
        )
      }
    >
      {rules.length === 0 ? (
        <SettingsEmpty
          title={t('empty.title')}
          description={t('empty.description')}
        />
      ) : (
        withKeys(rules).map(({ rule, key }, index) => (
          <SettingsListItem
            key={key}
            title={<RuleTitle rule={rule} />}
            description={
              <span className="font-mono">
                {t('from', { source: rule.source })}
              </span>
            }
            actions={
              readOnly ? null : (
                <>
                  <Tooltip
                    content={rule.kind === 'kept' ? t('keptHint') : t('edit')}
                  >
                    <Button
                      size="sm"
                      variant="ghost"
                      icon={EditIcon}
                      aria-label={t('edit')}
                      disabled={rule.kind === 'kept' || update.isPending}
                      onClick={() => setEditing(index)}
                    />
                  </Tooltip>
                  <Tooltip content={t('delete')}>
                    <Button
                      size="sm"
                      variant="ghost"
                      icon={DeleteIcon}
                      aria-label={t('delete')}
                      disabled={update.isPending}
                      onClick={() => remove(index)}
                    />
                  </Tooltip>
                </>
              )
            }
          />
        ))
      )}
      {editing !== undefined &&
      (editing === null || editingRule?.kind === 'editable') ? (
        <ScrubbingRuleDialog
          projectId={project.id}
          rule={editingRule?.kind === 'editable' ? editingRule : undefined}
          onSave={saveRule(editing)}
          onClose={() => setEditing(undefined)}
        />
      ) : null}
    </SettingSection>
  );
}

/** `[Mask] [Credit card numbers]`, as Sentry describes a rule. */
function RuleTitle({ rule }: { rule: ScrubbingRule }) {
  const t = useTranslations('projects.scrubbingRules');
  if (rule.kind === 'kept') {
    return (
      <span>
        {t('kept')} <code className="font-mono">{rule.ruleId}</code>
      </span>
    );
  }
  const what = rule.type === 'pattern' ? rule.pattern : t(`types.${rule.type}`);
  return (
    <span>
      [{t(`methods.${rule.method}.label`)}] [{what}]
      {rule.method === 'replace' && rule.placeholder
        ? ` ${t('with', { placeholder: rule.placeholder })}`
        : null}
    </span>
  );
}

/**
 * Each rule with a key from what it is: a rule has no id of its own, and two
 * alike are told apart by which of them comes first.
 */
function withKeys(rules: ScrubbingRule[]) {
  const seen = new Map<string, number>();
  return rules.map((rule) => {
    const content = JSON.stringify(rule);
    const nth = seen.get(content) ?? 0;
    seen.set(content, nth + 1);
    return { rule, key: `${content}#${nth}` };
  });
}

import type {
  AlertIntegration,
  AlertRuleResponse,
  AlertType,
} from '@rustrak/client';
import {
  Button,
  CloseIcon,
  cn,
  Field,
  FieldLabel,
  Input,
  Menu,
  NewIcon,
  Panel,
  SegmentedControl,
  SegmentedItem,
  Select,
  SelectItem,
  Skeleton,
  TestIcon,
  Text,
} from '@rustrak/ui';
import { useSelector } from '@tanstack/react-form';
import { useMutation } from '@tanstack/react-query';
import { type ReactNode, useMemo, useState, useTransition } from 'react';
import { toast } from 'sonner';
import { alertMutations } from '@/features/alert/api/mutations';
import { buildChannelsPayload } from '@/features/alert/lib/routing';
import {
  type AlertRuleFormData,
  alertRuleFormSchema,
} from '@/features/alert/model/alert-rule-form';
import { alertTypes } from '@/features/alert/model/alert-types';
import {
  COOLDOWN_PRESETS,
  channelsHref,
  cooldownUnit,
  defaultCooldown,
} from '@/features/alert/model/rule-summary';
import { useChannelRouting } from '@/features/alert/ui/hooks/use-channel-routing';
import type { ApiError } from '@/shared/api/query';
import { useTranslations } from '@/shared/i18n/use-translations';
import {
  applyServerFieldErrors,
  setServerErrors,
} from '@/shared/lib/form-errors';
import {
  conditionsFromForm,
  environmentsOf,
  formFromConditions,
  hasLevel,
  type IssueType,
  issueTypes,
  levels,
} from '@/shared/lib/rule-conditions';
import {
  fieldErrorText,
  revalidateLogic,
  useAppForm,
} from '@/shared/ui/components/app-form';
import { Link } from '@/shared/ui/components/link';
import { useToastFailure } from '@/shared/ui/hooks/use-toast-failure';
import { RuleSentence } from '../rule-sentence';
import { ChannelPicker } from './channel-picker/channel-picker';

/**
 * One alert's form, the whole screen, read as three steps: when it fires,
 * only if the event meets these conditions, then whom it tells and how
 * often. The rail holds the sentence it adds up to, beside the save button,
 * so what is saved is never a surprise.
 */
export function RuleEditor({
  projectId,
  rule,
  initialType,
  initialIssueType,
  metricMonitorHref,
  integrations,
  environments,
  onSaved,
  onCancel,
}: {
  projectId: number;
  rule: AlertRuleResponse | null;
  /** The trigger a new alert starts on. */
  initialType: AlertType;
  /** The only issue type a new alert starts on, if any. */
  initialIssueType?: IssueType;
  /** A new alert can be a metric monitor instead: where its form is. */
  metricMonitorHref?: string;
  integrations: AlertIntegration[];
  /** The project's environments, offered as choices. */
  environments: string[];
  onSaved: (rule: AlertRuleResponse) => void;
  onCancel: () => void;
}) {
  const t = useTranslations('alerts');
  const globalT = useTranslations();
  const toastFailure = useToastFailure();
  const create = useMutation(alertMutations.createRule(projectId));
  const update = useMutation(alertMutations.updateRule(projectId));
  const test = useMutation(alertMutations.testIntegration());
  const isPending = create.isPending || update.isPending;
  const [isTesting, startTest] = useTransition();
  const routing = useChannelRouting(rule, integrations);
  const schema = useMemo(() => alertRuleFormSchema(t), [t]);
  const form = useRuleForm(
    {
      name: rule?.name ?? '',
      alert_type: rule?.alert_type ?? initialType,
      selected_integration_ids: rule?.integration_ids ?? [],
      is_enabled: rule?.is_enabled ?? true,
      cooldown_minutes: rule?.cooldown_minutes ?? defaultCooldown(initialType),
      ...formFromConditions(rule?.conditions ?? {}),
      ...(initialIssueType && { issue_type: initialIssueType }),
      environments: environmentsOf(rule?.conditions ?? {}),
    },
    schema,
    (data) => onSubmit(data),
  );

  const values = useSelector(form.store, (state) => state.values);
  const selected = new Set(values.selected_integration_ids);
  const chosen = integrations.filter((i) => selected.has(i.id));

  function onSubmit(data: AlertRuleFormData) {
    if (!routing.validate(data.selected_integration_ids)) return;
    if (data.selected_integration_ids.length === 0) {
      setServerErrors(form, {
        fields: { selected_integration_ids: t('ruleDialog.selectAtLeastOne') },
      });
      return;
    }
    const body = {
      name: data.name,
      alert_type: data.alert_type,
      channels: buildChannelsPayload(
        data.selected_integration_ids,
        routing.routingMap,
        integrations,
      ),
      cooldown_minutes: data.cooldown_minutes,
      conditions: conditionsFromForm(data),
    };
    const callbacks = {
      onError: (error: ApiError) => {
        const applied = applyServerFieldErrors(form, error.error, {
          labels: { name: t('common.fieldName') },
          t: globalT,
        });
        if (applied.formLevel) {
          toast.error(t('ruleDialog.saveFailed'), {
            description: applied.formLevel,
          });
        }
      },
      onSuccess: (saved: AlertRuleResponse) => {
        toast.success(t(rule ? 'ruleDialog.updated' : 'ruleDialog.created'));
        onSaved(saved);
      },
    };
    if (rule) update.mutate({ ruleId: rule.id, body }, callbacks);
    else create.mutate(body, callbacks);
  }

  // A test sends through every chosen channel, routed as the saved rule
  // would be: the same payload, so an email gets its recipients as a list.
  // Several calls on one mutation: `mutateAsync` reports each, where
  // `mutate`'s callbacks would only answer the last, and the transition
  // spans them all where `isPending` would only follow the last.
  const sendTest = () =>
    startTest(async () => {
      if (!routing.validate(values.selected_integration_ids)) return;
      const payload = buildChannelsPayload(
        values.selected_integration_ids,
        routing.routingMap,
        integrations,
      );
      const names = new Map(integrations.map((i) => [i.id, i.name]));
      await Promise.all(
        payload.map(({ integration_id, routing_override }) => {
          const channel = names.get(integration_id) ?? String(integration_id);
          return test
            .mutateAsync({
              id: integration_id,
              routingOverride: routing_override,
            })
            .then(
              (answer) => {
                if (!answer.success) {
                  toast.error(t('editor.testFailed', { channel }), {
                    description: answer.message,
                  });
                } else if (answer.response_body) {
                  // What the channel answered is shown, and as neutral, as
                  // on its integration page: an email that reached only
                  // some of its recipients names the refused ones in here.
                  toast.info(t('editor.testSent', { channel }), {
                    description: answer.response_body,
                  });
                } else {
                  toast.success(t('editor.testSent', { channel }));
                }
              },
              (error: ApiError) =>
                toastFailure(t('editor.testFailed', { channel }), error),
            );
        }),
      );
    });

  return (
    <form.AppForm>
      <form.Form className="flex min-h-0 flex-1 max-lg:flex-col max-lg:overflow-y-auto">
        <div className="min-w-0 flex-1 lg:overflow-y-auto">
          <div className="mx-auto flex max-w-5xl flex-col gap-4 px-page-gutter py-6">
            <form.Field name="name">
              {(field) => {
                const error = fieldErrorText(field.state.meta.errors);
                return (
                  <Field>
                    <FieldLabel>{t('editor.name')}</FieldLabel>
                    <Input
                      name={field.name}
                      placeholder={t('editor.namePlaceholder')}
                      invalid={Boolean(error)}
                      value={field.state.value}
                      onChange={(e) => field.handleChange(e.target.value)}
                      onBlur={field.handleBlur}
                    />
                    <FieldMessage error={error} />
                  </Field>
                );
              }}
            </form.Field>

            <Step
              n={1}
              title={t('editor.steps.when.title')}
              hint={t('editor.steps.when.hint')}
            >
              <TriggerChoice
                form={form}
                metricMonitorHref={rule ? undefined : metricMonitorHref}
              />
            </Step>

            <Step
              n={2}
              title={t('editor.steps.if.title')}
              hint={t('editor.steps.if.hint')}
              flush
            >
              <Filters form={form} environments={environments} />
            </Step>

            <Step
              n={3}
              title={t('editor.steps.then.title')}
              hint={t.rich('editor.notifyHint', {
                link: (chunks) => (
                  <Link
                    href={channelsHref(projectId)}
                    className="text-fg-secondary underline hover:text-fg"
                  >
                    {chunks}
                  </Link>
                ),
              })}
              flush
              footer={<Frequency form={form} />}
            >
              {integrations.length === 0 ? (
                <Text variant="meta" tone="subtle" className="px-5">
                  {t('editor.noChannels')}
                </Text>
              ) : (
                <form.Field name="selected_integration_ids">
                  {(field) => (
                    <ChannelPicker
                      integrations={integrations}
                      routing={routing}
                      disabled={isPending}
                      value={field.state.value}
                      onChange={field.handleChange}
                      error={fieldErrorText(field.state.meta.errors)}
                    />
                  )}
                </form.Field>
              )}
            </Step>
          </div>
        </div>

        {/* The rail: the sentence the form adds up to, and what to do with it. */}
        <aside className="flex flex-col gap-4 border-border-divider bg-aside px-5 py-5 max-lg:border-t lg:w-88 lg:shrink-0 lg:border-l xl:w-96">
          <h2 className="text-column text-fg-meta">{t('editor.summary')}</h2>
          <p className="text-body text-fg-secondary leading-relaxed">
            <RuleSentence
              rule={{
                type: values.alert_type,
                environments: values.environments,
                // One left in the form by another trigger is not saved.
                minLevel: hasLevel(values.alert_type)
                  ? values.min_level
                  : 'any',
                minEvents: values.min_events,
                issueType: values.issue_type,
                issueTypeInclude: values.issue_type_include,
                cooldownMinutes: values.cooldown_minutes,
                // Dispatch skips a disabled integration; so does the sentence.
                channels: chosen.filter((i) => i.is_enabled).map((i) => i.name),
              }}
            />
          </p>
          <div className="flex flex-col gap-2 border-border-divider border-t pt-4">
            <Button type="submit" variant="primary" loading={isPending}>
              {t(rule ? 'ruleDialog.saveChanges' : 'editor.create')}
            </Button>
            <Button
              icon={TestIcon}
              loading={isTesting}
              disabled={values.selected_integration_ids.length === 0}
              onClick={sendTest}
            >
              {t('editor.test')}
            </Button>
            <Button variant="ghost" onClick={onCancel}>
              {t('common.cancel')}
            </Button>
          </div>
        </aside>
      </form.Form>
    </form.AppForm>
  );
}

/**
 * The editor's layout with its fields still to come: what a page holding
 * the editor shows while the rule and its channels load.
 */
export function RuleEditorSkeleton() {
  const t = useTranslations('alerts');
  return (
    <div className="flex min-h-0 flex-1 max-lg:flex-col max-lg:overflow-y-auto">
      <div className="min-w-0 flex-1 lg:overflow-y-auto">
        <div className="mx-auto flex max-w-5xl flex-col gap-4 px-page-gutter py-6">
          <Skeleton className="h-14 w-full" />
          {(['when', 'if', 'then'] as const).map((step, i) => (
            <Step
              key={step}
              n={i + 1}
              title={t(`editor.steps.${step}.title`)}
              hint={t(`editor.steps.${step}.hint`)}
            >
              <Skeleton className="h-16 w-full" />
            </Step>
          ))}
        </div>
      </div>
      <aside className="flex flex-col gap-4 border-border-divider bg-aside px-5 py-5 max-lg:border-t lg:w-88 lg:shrink-0 lg:border-l xl:w-96">
        <h2 className="text-column text-fg-meta">{t('editor.summary')}</h2>
        <div className="flex flex-col gap-2">
          <Skeleton className="h-4 w-full" />
          <Skeleton className="h-4 w-2/3" />
        </div>
      </aside>
    </div>
  );
}

function useRuleForm(
  defaultValues: AlertRuleFormData,
  schema: ReturnType<typeof alertRuleFormSchema>,
  onSubmit: (data: AlertRuleFormData) => void,
) {
  return useAppForm({
    defaultValues,
    validationLogic: revalidateLogic(),
    validators: { onDynamic: schema },
    onSubmit: ({ value }) => onSubmit(value),
  });
}

type RuleForm = ReturnType<typeof useRuleForm>;

/** An emptied number input holds NaN; it shows as empty, not as "NaN". */
const numberValue = (value: number) => (Number.isNaN(value) ? '' : value);

/** A field's validation message, under it. */
function FieldMessage({ error }: { error: string | undefined }) {
  return error ? (
    <span className="text-sev-error-fg text-meta">{error}</span>
  ) : null;
}

/** One step of the rule, numbered in the order it reads: when, if, then. */
function Step({
  n,
  title,
  hint,
  flush,
  footer,
  children,
}: {
  n: number;
  title: string;
  hint: ReactNode;
  flush?: boolean;
  footer?: ReactNode;
  children: ReactNode;
}) {
  return (
    <Panel
      title={
        <span className="flex items-center gap-2.5">
          <span className="flex size-5 shrink-0 items-center justify-center rounded-full bg-surface-chip font-mono text-fg-secondary text-meta">
            {n}
          </span>
          {title}
        </span>
      }
      hint={<span className="ps-7.5">{hint}</span>}
      flush={flush}
      footer={footer}
    >
      {children}
    </Panel>
  );
}

/** What the alert fires on: one option per trigger, side by side. */
function TriggerChoice({
  form,
  metricMonitorHref,
}: {
  form: RuleForm;
  /** A new alert only: a metric threshold, which is its own form. */
  metricMonitorHref?: string;
}) {
  const t = useTranslations('alerts');
  const current = useSelector(form.store, (state) => state.values.alert_type);
  return (
    <div className="grid gap-2 sm:grid-cols-3">
      {alertTypes.map(({ type }) => {
        const on = current === type;
        return (
          <button
            key={type}
            type="button"
            aria-pressed={on}
            onClick={() => {
              // A cooldown still at the old trigger's default follows the new one.
              if (
                form.getFieldValue('cooldown_minutes') ===
                defaultCooldown(current)
              ) {
                form.setFieldValue('cooldown_minutes', defaultCooldown(type));
              }
              form.setFieldValue('alert_type', type);
              // Only new issues show the event count; one left invalid
              // there would block the save from a field no longer on screen.
              const minEvents = form.getFieldValue('min_events');
              if (
                type !== 'new_issue' &&
                !(Number.isInteger(minEvents) && minEvents >= 1)
              ) {
                form.setFieldValue('min_events', 1);
              }
            }}
            className={cn(
              'flex items-start gap-2.5 rounded-lg border px-3 py-2.5 text-left transition-colors',
              on
                ? 'border-border-brand bg-success-surface'
                : 'border-border-subtle hover:bg-surface-hover',
            )}
          >
            <span
              className={cn(
                'mt-0.5 flex size-3.5 shrink-0 items-center justify-center rounded-full border',
                on ? 'border-fg-brand' : 'border-border-strong',
              )}
            >
              {on ? (
                <span className="size-1.5 rounded-full bg-fg-brand" />
              ) : null}
            </span>
            <span className="flex min-w-0 flex-col gap-0.5">
              <span className="font-medium text-body text-fg">
                {t(`types.${type}.name`)}
              </span>
              <span className="text-fg-subtle text-hint">
                {t(`types.${type}.description`)}
              </span>
            </span>
          </button>
        );
      })}
      {metricMonitorHref ? (
        <Link
          href={metricMonitorHref}
          className="flex flex-col gap-0.5 rounded-lg border border-border-subtle px-3 py-2.5 text-left transition-colors hover:bg-surface-hover"
        >
          <span className="font-medium text-body text-fg">
            {t('types.metric_monitor.name')}
          </span>
          <span className="text-fg-subtle text-hint">
            {t('types.metric_monitor.description')}
          </span>
        </Link>
      ) : null}
    </div>
  );
}

type FilterKey = 'environment' | 'level' | 'issueType' | 'events';

/** The filters a trigger can take, in the order they are offered. */
function filtersFor(type: AlertType): FilterKey[] {
  if (type === 'new_feedback') return ['environment'];
  if (type === 'resolved') return ['environment', 'issueType'];
  if (type === 'new_issue')
    return ['environment', 'level', 'issueType', 'events'];
  return ['environment', 'level', 'issueType'];
}

/** The filters a saved rule already sets. */
function setFilters(values: AlertRuleFormData): Set<FilterKey> {
  const on = new Set<FilterKey>();
  if (values.environments.length > 0) on.add('environment');
  if (values.min_level !== 'any') on.add('level');
  if (values.issue_type !== 'any') on.add('issueType');
  if (values.min_events > 1) on.add('events');
  return on;
}

/**
 * The conditions an event must meet, as Sentry builds them: one row per
 * filter -- what it looks at, how it compares, the value -- added from a
 * menu, so a rule shows only what it actually checks. A filter removed goes
 * back to its default, which checks nothing.
 */
function Filters({
  form,
  environments,
}: {
  form: RuleForm;
  environments: string[];
}) {
  const t = useTranslations('alerts');
  const values = useSelector(form.store, (state) => state.values);
  const [shown, setShown] = useState(() => setFilters(values));
  const offered = filtersFor(values.alert_type);
  const rows = offered.filter((key) => shown.has(key));
  const addable = offered.filter((key) => !shown.has(key));

  const add = (key: FilterKey) => {
    setShown(new Set([...shown, key]));
    if (key === 'level') form.setFieldValue('min_level', 'error');
    if (key === 'issueType') {
      form.setFieldValue('issue_type', 'uptime_domain_failure');
      form.setFieldValue('issue_type_include', true);
    }
    if (key === 'events') form.setFieldValue('min_events', 10);
  };
  const remove = (key: FilterKey) => {
    setShown(new Set([...shown].filter((k) => k !== key)));
    if (key === 'environment') form.setFieldValue('environments', []);
    if (key === 'level') form.setFieldValue('min_level', 'any');
    if (key === 'issueType') {
      form.setFieldValue('issue_type', 'any');
      form.setFieldValue('issue_type_include', true);
    }
    if (key === 'events') form.setFieldValue('min_events', 1);
  };

  return (
    <div className="flex flex-col">
      {rows.length === 0 ? (
        <p className="border-border-divider border-y px-5 py-4 text-fg-subtle text-meta">
          {t('editor.filters.none')}
        </p>
      ) : (
        <div className="divide-y divide-border-divider border-border-divider border-y">
          {rows.map((key) => (
            <FilterRow
              key={key}
              label={t(`editor.filters.fields.${key}`)}
              onRemove={() => remove(key)}
              removeLabel={t('editor.filters.remove', {
                filter: t(`editor.filters.fields.${key}`),
              })}
              operator={<FilterOperator filter={key} form={form} />}
            >
              <FilterValue
                filter={key}
                form={form}
                environments={environments}
              />
            </FilterRow>
          ))}
        </div>
      )}
      {addable.length > 0 ? (
        <div className="px-5 pt-3">
          <Menu
            trigger={
              <Button variant="ghost" size="sm" icon={NewIcon}>
                {t('editor.filters.add')}
              </Button>
            }
            popupClassName="w-64"
            actions={addable.map((key) => ({
              id: key,
              label: t(`editor.filters.fields.${key}`),
              hint: t(`editor.filters.hints.${key}`),
              onSelect: () => add(key),
            }))}
          />
        </div>
      ) : null}
    </div>
  );
}

/** How a filter compares: fixed for most, a choice for the issue type. */
const OPERATOR = {
  environment: 'oneOf',
  level: 'atLeast',
  events: 'reaches',
} as const;

function FilterOperator({
  filter,
  form,
}: {
  filter: FilterKey;
  form: RuleForm;
}) {
  const t = useTranslations('alerts');
  const include = useSelector(
    form.store,
    (state) => state.values.issue_type_include,
  );
  if (filter !== 'issueType') {
    return (
      <span className="px-1 text-fg-subtle text-meta">
        {t(`editor.filters.ops.${OPERATOR[filter]}`)}
      </span>
    );
  }
  return (
    <ChoiceSelect
      label={t('editor.filters.operator', {
        filter: t('editor.filters.fields.issueType'),
      })}
      value={String(include)}
      items={{
        true: t('editor.filters.ops.is'),
        false: t('editor.filters.ops.isNot'),
      }}
      onChange={(v) => form.setFieldValue('issue_type_include', v === 'true')}
    />
  );
}

/** What a filter compares against. */
function FilterValue({
  filter,
  form,
  environments,
}: {
  filter: FilterKey;
  form: RuleForm;
  environments: string[];
}) {
  const t = useTranslations('alerts');
  const values = useSelector(form.store, (state) => state.values);
  if (filter === 'environment') {
    return <EnvironmentsValue form={form} environments={environments} />;
  }
  if (filter === 'level') {
    return (
      <ChoiceSelect
        label={t('editor.filters.fields.level')}
        value={values.min_level}
        items={Object.fromEntries(levels.map((l) => [l, l]))}
        onChange={(v) =>
          form.setFieldValue('min_level', v as typeof values.min_level)
        }
      />
    );
  }
  if (filter === 'issueType') {
    return (
      <ChoiceSelect
        label={t('editor.filters.fields.issueType')}
        value={values.issue_type}
        items={Object.fromEntries(
          issueTypes.map((v) => [v, t(`editor.filters.issueTypes.${v}`)]),
        )}
        onChange={(v) =>
          form.setFieldValue('issue_type', v as typeof values.issue_type)
        }
      />
    );
  }
  return (
    <form.Field name="min_events">
      {(field) => {
        const error = fieldErrorText(field.state.meta.errors);
        return (
          <div className="flex flex-col gap-1">
            <Input
              type="number"
              min={1}
              aria-label={t('editor.filters.fields.events')}
              boxClassName="w-36"
              name={field.name}
              invalid={Boolean(error)}
              value={numberValue(field.state.value)}
              onChange={(e) => field.handleChange(e.target.valueAsNumber)}
              onBlur={field.handleBlur}
              action={
                <span className="pe-2 text-fg-subtle text-meta">
                  {t('editor.filters.eventsUnit')}
                </span>
              }
            />
            <FieldMessage error={error} />
          </div>
        );
      }}
    </form.Field>
  );
}

/** One filter: what it looks at, how it compares, the value, and a way out. */
function FilterRow({
  label,
  operator,
  onRemove,
  removeLabel,
  children,
}: {
  label: string;
  operator: ReactNode;
  onRemove: () => void;
  removeLabel: string;
  children: ReactNode;
}) {
  return (
    <div className="grid grid-cols-[9rem_9rem_minmax(0,1fr)_auto] items-start gap-3 px-5 py-3 max-md:grid-cols-[minmax(0,1fr)_auto]">
      <span className="flex h-control-md items-center font-medium text-body text-fg">
        {label}
      </span>
      <span className="flex min-h-control-md items-center max-md:order-3 max-md:col-span-2">
        {operator}
      </span>
      <div className="min-w-0 max-md:order-4 max-md:col-span-2">{children}</div>
      <Button
        variant="ghost"
        size="sm"
        icon={CloseIcon}
        aria-label={removeLabel}
        onClick={onRemove}
        className="max-md:order-2"
      />
    </div>
  );
}

/** A closed set as a dropdown. */
function ChoiceSelect({
  label,
  value,
  items,
  onChange,
}: {
  /** The dropdown's accessible name: the row's label is a plain span. */
  label: string;
  value: string;
  items: Record<string, string>;
  onChange: (value: string) => void;
}) {
  return (
    <Select
      aria-label={label}
      value={value}
      items={items}
      onValueChange={(v) => onChange(v)}
      className="w-full max-w-64"
    >
      {Object.entries(items).map(([v, label]) => (
        <SelectItem key={v} value={v}>
          {label}
        </SelectItem>
      ))}
    </Select>
  );
}

/**
 * The environments that count: picked from those the project has seen, or a
 * name typed in, so a rule can wait for one that has not sent anything yet.
 */
function EnvironmentsValue({
  form,
  environments,
}: {
  form: RuleForm;
  environments: string[];
}) {
  const t = useTranslations('alerts');
  const [draft, setDraft] = useState('');
  const chosenEnvs = useSelector(
    form.store,
    (state) => state.values.environments,
  );
  const chosen = new Set(chosenEnvs);
  const envOptions = [...new Set([...environments, ...chosenEnvs])];
  const setEnvs = (next: string[]) => form.setFieldValue('environments', next);
  const add = () => {
    const name = draft.trim();
    if (name && !chosen.has(name)) setEnvs([...chosenEnvs, name]);
    setDraft('');
  };
  return (
    <div className="flex flex-wrap items-center gap-1.5">
      {envOptions.map((env) => (
        <Chip
          key={env}
          mono
          selected={chosen.has(env)}
          onClick={() =>
            setEnvs(
              chosen.has(env)
                ? chosenEnvs.filter((e) => e !== env)
                : [...chosenEnvs, env],
            )
          }
        >
          {env}
        </Chip>
      ))}
      <Input
        value={draft}
        placeholder={t('editor.newEnvironment')}
        aria-label={t('editor.newEnvironment')}
        boxClassName="w-40"
        className="font-mono"
        onChange={(e) => setDraft(e.target.value)}
        // Leaving the field adds what it holds: clicking Save blurs it
        // first, so a typed name is never dropped from the rule.
        onBlur={add}
        onKeyDown={(e) => {
          if (e.key !== 'Enter') return;
          e.preventDefault();
          add();
        }}
        action={
          <Button size="sm" variant="ghost" onClick={add}>
            {t('editor.addEnvironment')}
          </Button>
        }
      />
    </div>
  );
}

/** How often the alert may notify: a preset, or minutes typed in. */
function Frequency({ form }: { form: RuleForm }) {
  const t = useTranslations('alerts');
  return (
    <form.Field name="cooldown_minutes">
      {(field) => {
        const error = fieldErrorText(field.state.meta.errors);
        return (
          <div className="flex flex-col gap-1.5">
            <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
              <span className="font-medium text-body text-fg">
                {t('editor.frequency')}
              </span>
              {/* A typed value that is no preset leaves none of them lit. */}
              <SegmentedControl
                aria-label={t('editor.frequency')}
                value={String(field.state.value)}
                onValueChange={(value) => field.handleChange(Number(value))}
              >
                {COOLDOWN_PRESETS.map((minutes) => {
                  const unit = cooldownUnit(minutes);
                  return (
                    <SegmentedItem key={minutes} value={String(minutes)}>
                      {unit
                        ? t(`editor.every.${unit.unit}`, { count: unit.value })
                        : t('editor.everyTime')}
                    </SegmentedItem>
                  );
                })}
              </SegmentedControl>
              <Input
                type="number"
                min={0}
                aria-label={t('editor.customMinutes')}
                boxClassName="w-28"
                action={
                  <span className="pe-2 text-fg-subtle text-meta">
                    {t('ruleDialog.minutesUnit')}
                  </span>
                }
                name={field.name}
                invalid={Boolean(error)}
                value={numberValue(field.state.value)}
                onChange={(e) => field.handleChange(e.target.valueAsNumber)}
                onBlur={field.handleBlur}
              />
            </div>
            <span className="text-fg-subtle text-hint">
              {t('editor.frequencyHint')}
            </span>
            <FieldMessage error={error} />
          </div>
        );
      }}
    </form.Field>
  );
}

/** One option of a multiple choice, pressed or not. */
function Chip({
  selected,
  mono,
  onClick,
  children,
}: {
  selected: boolean;
  mono?: boolean;
  onClick: () => void;
  children: ReactNode;
}) {
  return (
    <Button
      size="sm"
      variant={selected ? 'secondary' : 'ghost'}
      selected={selected}
      onClick={onClick}
      className={cn(mono && 'font-mono', !selected && 'border border-border')}
    >
      {children}
    </Button>
  );
}

import type { MetricMonitor, MetricSummary } from '@rustrak/client';
import { Button, Input, Select, SelectItem } from '@rustrak/ui';
import { useSelector } from '@tanstack/react-form';
import { useMutation } from '@tanstack/react-query';
import { type ReactNode, useMemo } from 'react';
import { toast } from 'sonner';
import { useFormatter } from 'use-intl';
import { metricMutations } from '@/features/metric/api/mutations';
import {
  COMPARISONS,
  inputFromForm,
  type MetricMonitorForm,
  metricMonitorSchema,
  WINDOWS,
} from '@/features/metric/model/metric-monitor';
import {
  AGGREGATES,
  type MetricRef,
  metricFromId,
  metricId,
  unitSuffix,
} from '@/features/metric/model/metric-view';
import type { ApiError } from '@/shared/api/query';
import { useTranslations } from '@/shared/i18n/use-translations';
import { applyServerFieldErrors } from '@/shared/lib/form-errors';
import {
  fieldErrorText,
  revalidateLogic,
  useAppForm,
} from '@/shared/ui/components/app-form';
import { FormRow } from '@/shared/ui/components/form-row';
import { usePermissionsLater } from '@/shared/ui/hooks/use-permissions';

/** Every environment, in the environment select. */
const ALL = '';

/**
 * A metric monitor, as an alert is made: the metric query it reads, then
 * the rule, with the sentence it adds up to beside them. Opened from the
 * alerts, or from the metrics page with the query on screen filled in.
 */
export function MetricMonitorEditor({
  projectId,
  monitor,
  initial,
  metrics,
  environments,
  onSaved,
  onCancel,
}: {
  projectId: number;
  /** Absent when creating. */
  monitor?: MetricMonitor;
  initial: MetricMonitorForm;
  /** The metrics the project sends, to pick from. */
  metrics: MetricSummary[];
  environments: string[];
  onSaved: (monitor: MetricMonitor) => void;
  onCancel: () => void;
}) {
  const t = useTranslations('metrics');
  const globalT = useTranslations();
  const format = useFormatter();
  const create = useMutation(metricMutations.createMonitor(projectId));
  const update = useMutation(
    metricMutations.updateMonitor(projectId, monitor?.id ?? ''),
  );
  const remove = useMutation(
    metricMutations.deleteMonitor(projectId, monitor?.id ?? ''),
  );
  const isPending = create.isPending || update.isPending || remove.isPending;
  const canDelete = usePermissionsLater().can('monitors', 'delete', projectId);

  const schema = useMemo(() => metricMonitorSchema(t), [t]);
  const form = useMonitorForm(initial, schema, (value) => onSubmit(value));
  const values = useSelector(form.store, (state) => state.values);

  // The one being edited stays a choice even if it sent nothing lately.
  const choices = useMemo(() => {
    const ids = new Set(metrics.map(metricId));
    const own = metricFromId(initial.metric);
    return own && !ids.has(initial.metric) ? [own, ...metrics] : metrics;
  }, [metrics, initial.metric]);
  const ref = metricFromId(values.metric);
  const unit = unitSuffix(
    choices.find((m) => metricId(m) === values.metric)?.unit,
  );

  function onSubmit(data: MetricMonitorForm) {
    const callbacks = {
      onError: (error: ApiError) => {
        const applied = applyServerFieldErrors(form, error.error, {
          map: { metric_name: 'metric', metric_type: 'metric' },
          labels: {
            name: t('monitors.form.name'),
            metric: t('monitors.form.metric'),
            aggregate: t('monitors.form.aggregate'),
            query: t('monitors.form.filters'),
            threshold: t('monitors.form.threshold'),
            window_minutes: t('monitors.form.window'),
          },
          t: globalT,
        });
        if (applied.formLevel) {
          toast.error(t('monitors.form.saveFailed'), {
            description: applied.formLevel,
          });
        }
      },
      onSuccess: (saved: MetricMonitor) => {
        toast.success(
          t(monitor ? 'monitors.form.saved' : 'monitors.form.created'),
        );
        onSaved(saved);
      },
    };
    const input = inputFromForm(data);
    if (monitor) update.mutate(input, callbacks);
    else create.mutate(input, callbacks);
  }

  return (
    <form.AppForm>
      <form.Form className="flex min-h-0 flex-1 max-lg:flex-col max-lg:overflow-y-auto">
        <div className="flex min-w-0 flex-1 flex-col divide-y divide-border-divider lg:overflow-y-auto">
          <form.Field name="name">
            {(field) => (
              <FormRow label={t('monitors.form.name')}>
                <Input
                  name={field.name}
                  placeholder={t('monitors.form.namePlaceholder')}
                  autoComplete="off"
                  disabled={isPending}
                  invalid={Boolean(fieldErrorText(field.state.meta.errors))}
                  value={field.state.value}
                  onChange={(e) => field.handleChange(e.target.value)}
                  onBlur={field.handleBlur}
                />
                <FieldMessage errors={field.state.meta.errors} />
              </FormRow>
            )}
          </form.Field>

          <MetricRow form={form} choices={choices} disabled={isPending} />

          <form.Field name="query">
            {(field) => (
              <FormRow
                label={t('monitors.form.filters')}
                hint={t('monitors.form.filtersHint')}
              >
                <Input
                  name={field.name}
                  placeholder="queue:emails route:/pay"
                  autoComplete="off"
                  disabled={isPending}
                  className="font-mono"
                  invalid={Boolean(fieldErrorText(field.state.meta.errors))}
                  value={field.state.value}
                  onChange={(e) => field.handleChange(e.target.value)}
                  onBlur={field.handleBlur}
                />
                <FieldMessage errors={field.state.meta.errors} />
              </FormRow>
            )}
          </form.Field>

          <form.Field name="environment">
            {(field) => (
              <FormRow label={t('monitors.form.environment')}>
                <Select
                  value={field.state.value}
                  onValueChange={field.handleChange}
                  items={{
                    [ALL]: t('monitors.form.allEnvironments'),
                    ...Object.fromEntries(environments.map((e) => [e, e])),
                  }}
                  disabled={isPending}
                  aria-label={t('monitors.form.environment')}
                  className="w-64"
                >
                  <SelectItem value={ALL}>
                    {t('monitors.form.allEnvironments')}
                  </SelectItem>
                  {[
                    ...new Set(
                      [...environments, field.state.value].filter(Boolean),
                    ),
                  ].map((e) => (
                    <SelectItem key={e} value={e}>
                      {e}
                    </SelectItem>
                  ))}
                </Select>
              </FormRow>
            )}
          </form.Field>

          <ConditionRow form={form} unit={unit} disabled={isPending} />
        </div>

        <SummaryRail
          sentence={
            ref && values.aggregate && !Number.isNaN(values.threshold)
              ? t('monitors.sentence', {
                  aggregate: t(`aggregates.${values.aggregate as 'sum'}`),
                  name: ref.name,
                  comparison: t(`monitors.comparison.${values.comparison}`),
                  threshold: `${format.number(values.threshold)}${unit ? ` ${unit}` : ''}`,
                  window: t('monitors.window', {
                    minutes: values.window_minutes,
                  }),
                })
              : t('monitors.form.summaryEmpty')
          }
          editing={Boolean(monitor)}
          canDelete={canDelete}
          saving={create.isPending || update.isPending}
          deleting={remove.isPending}
          disabled={isPending}
          onCancel={onCancel}
          onDelete={() =>
            remove.mutate(undefined, {
              onSuccess: () => {
                toast.success(t('monitors.form.deleted'));
                onCancel();
              },
              onError: (error) =>
                toast.error(t('monitors.form.deleteFailed'), {
                  description: error.message,
                }),
            })
          }
        >
          <form.RootError />
        </SummaryRail>
      </form.Form>
    </form.AppForm>
  );
}

function useMonitorForm(
  defaultValues: MetricMonitorForm,
  schema: ReturnType<typeof metricMonitorSchema>,
  onSubmit: (data: MetricMonitorForm) => void,
) {
  return useAppForm({
    defaultValues,
    validationLogic: revalidateLogic(),
    validators: { onDynamic: schema },
    onSubmit: ({ value }) => onSubmit(value),
  });
}

type MonitorForm = ReturnType<typeof useMonitorForm>;

/** The metric the monitor reads, and how its samples fold. */
function MetricRow({
  form,
  choices,
  disabled,
}: {
  form: MonitorForm;
  choices: MetricRef[];
  disabled: boolean;
}) {
  const t = useTranslations('metrics');
  const metric = useSelector(form.store, (state) => state.values.metric);
  const ref = metricFromId(metric);
  return (
    <FormRow
      label={t('monitors.form.metric')}
      hint={t('monitors.form.metricHint')}
    >
      <div className="flex flex-wrap items-start gap-2">
        <form.Field name="metric">
          {(field) => (
            <Select
              value={field.state.value || null}
              placeholder={t('monitors.form.metricPlaceholder')}
              onValueChange={(next) => {
                field.handleChange(next);
                // Another type folds differently: its own default.
                const type = metricFromId(next)?.metric_type;
                if (type) {
                  form.setFieldValue('aggregate', AGGREGATES[type][0] ?? '');
                }
              }}
              items={Object.fromEntries(
                choices.map((m) => [
                  metricId(m),
                  m.unit ? `${m.name} (${m.unit})` : m.name,
                ]),
              )}
              invalid={Boolean(fieldErrorText(field.state.meta.errors))}
              disabled={disabled}
              aria-label={t('monitors.form.metric')}
              className="w-80 max-w-full font-mono"
            >
              {choices.map((m) => (
                <SelectItem key={metricId(m)} value={metricId(m)}>
                  {`${m.name} · ${t(`types.${m.metric_type}`)}${m.unit ? ` · ${m.unit}` : ''}`}
                </SelectItem>
              ))}
            </Select>
          )}
        </form.Field>
        <form.Field name="aggregate">
          {(field) => (
            <Select
              value={field.state.value || null}
              onValueChange={field.handleChange}
              items={Object.fromEntries(
                (ref ? AGGREGATES[ref.metric_type] : []).map((a) => [
                  a,
                  t(`aggregates.${a}`),
                ]),
              )}
              disabled={disabled || !ref}
              aria-label={t('monitors.form.aggregate')}
              className="w-40"
            >
              {(ref ? AGGREGATES[ref.metric_type] : []).map((a) => (
                <SelectItem key={a} value={a}>
                  {t(`aggregates.${a}`)}
                </SelectItem>
              ))}
            </Select>
          )}
        </form.Field>
      </div>
      <form.Subscribe
        selector={(state) =>
          fieldErrorText([
            ...(state.fieldMeta.metric?.errors ?? []),
            ...(state.fieldMeta.aggregate?.errors ?? []),
          ])
        }
      >
        {(error) => <FieldMessage errors={error ? [error] : []} />}
      </form.Subscribe>
    </FormRow>
  );
}

/** Which side of the threshold, over which window. */
function ConditionRow({
  form,
  unit,
  disabled,
}: {
  form: MonitorForm;
  unit: string;
  disabled: boolean;
}) {
  const t = useTranslations('metrics');
  return (
    <FormRow
      label={t('monitors.form.condition')}
      hint={t('monitors.form.conditionHint')}
    >
      <div className="flex flex-wrap items-center gap-2">
        <form.Field name="comparison">
          {(field) => (
            <Select
              value={field.state.value}
              onValueChange={(next) =>
                field.handleChange(next as 'above' | 'below')
              }
              items={Object.fromEntries(
                COMPARISONS.map((c) => [c, t(`monitors.comparison.${c}`)]),
              )}
              disabled={disabled}
              aria-label={t('monitors.form.when')}
              className="w-40"
            >
              {COMPARISONS.map((c) => (
                <SelectItem key={c} value={c}>
                  {t(`monitors.comparison.${c}`)}
                </SelectItem>
              ))}
            </Select>
          )}
        </form.Field>
        <form.Field name="threshold">
          {(field) => (
            <Input
              type="number"
              inputMode="decimal"
              step="any"
              name={field.name}
              aria-label={t('monitors.form.threshold')}
              disabled={disabled}
              boxClassName="w-32"
              className="tabular-nums"
              invalid={Boolean(fieldErrorText(field.state.meta.errors))}
              value={Number.isNaN(field.state.value) ? '' : field.state.value}
              onChange={(e) => field.handleChange(e.target.valueAsNumber)}
              onBlur={field.handleBlur}
            />
          )}
        </form.Field>
        {unit ? <span className="text-fg-subtle text-meta">{unit}</span> : null}
        <span className="text-fg-subtle text-meta">
          {t('monitors.form.over')}
        </span>
        <form.Field name="window_minutes">
          {(field) => (
            <Select
              value={String(field.state.value)}
              onValueChange={(next) => field.handleChange(Number(next))}
              items={Object.fromEntries(
                WINDOWS.map((w) => [
                  String(w),
                  t('monitors.window', { minutes: w }),
                ]),
              )}
              disabled={disabled}
              aria-label={t('monitors.form.window')}
              className="w-32"
            >
              {WINDOWS.map((w) => (
                <SelectItem key={w} value={String(w)}>
                  {t('monitors.window', { minutes: w })}
                </SelectItem>
              ))}
            </Select>
          )}
        </form.Field>
      </div>
      <form.Subscribe
        selector={(state) =>
          fieldErrorText(state.fieldMeta.threshold?.errors ?? [])
        }
      >
        {(error) => <FieldMessage errors={error ? [error] : []} />}
      </form.Subscribe>
    </FormRow>
  );
}

/** The rail: the sentence the form adds up to, and what to do with it. */
function SummaryRail({
  sentence,
  editing,
  canDelete,
  saving,
  deleting,
  disabled,
  onCancel,
  onDelete,
  children,
}: {
  sentence: string;
  editing: boolean;
  canDelete: boolean;
  saving: boolean;
  deleting: boolean;
  disabled: boolean;
  onCancel: () => void;
  onDelete: () => void;
  children: ReactNode;
}) {
  const t = useTranslations('metrics');
  return (
    <aside className="flex flex-col gap-4 border-border-divider bg-aside px-5 py-5 max-lg:border-t lg:w-88 lg:shrink-0 lg:border-l xl:w-96">
      <h2 className="text-column text-fg-meta">{t('monitors.form.summary')}</h2>
      <p className="text-body text-fg-secondary leading-relaxed">{sentence}</p>
      <p className="text-fg-subtle text-hint">{t('monitors.form.issueHint')}</p>
      <div className="flex flex-col gap-2 border-border-divider border-t pt-4">
        <Button
          type="submit"
          variant="primary"
          loading={saving}
          disabled={disabled}
        >
          {t(editing ? 'monitors.form.save' : 'monitors.form.create')}
        </Button>
        <Button variant="ghost" onClick={onCancel} disabled={disabled}>
          {t('monitors.form.cancel')}
        </Button>
        {editing && canDelete ? (
          <Button
            variant="danger"
            loading={deleting}
            disabled={disabled}
            onClick={onDelete}
          >
            {t('monitors.form.delete')}
          </Button>
        ) : null}
      </div>
      {children}
    </aside>
  );
}

/** A field's validation message, under it. */
function FieldMessage({ errors }: { errors: readonly unknown[] }) {
  const error = fieldErrorText(errors);
  return error ? (
    <span className="text-sev-error-fg text-meta">{error}</span>
  ) : null;
}

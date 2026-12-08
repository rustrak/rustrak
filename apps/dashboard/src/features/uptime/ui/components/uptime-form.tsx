import type { UptimeMonitorResponse } from '@rustrak/client';
import {
  Button,
  Input,
  NewIcon,
  RemoveIcon,
  Select,
  SelectItem,
  Skeleton,
  Switch,
  Textarea,
} from '@rustrak/ui';
import { useMutation } from '@tanstack/react-query';
import { lazy, Suspense, useMemo } from 'react';
import { toast } from 'sonner';
import { uptimeMutations } from '@/features/uptime/api/mutations';
import { uptimeHref, uptimeListHref } from '@/features/uptime/lib/href';
import {
  DEFAULT_UPTIME_FORM,
  formFromMonitor,
  INTERVALS,
  inputFromForm,
  METHODS,
  type UptimeFormData,
  uptimeFormSchema,
} from '@/features/uptime/model/uptime-form';
import type { ApiError } from '@/shared/api/query';
import { useTranslations } from '@/shared/i18n/use-translations';
import { applyServerFieldErrors } from '@/shared/lib/form-errors';
import {
  fieldErrorText,
  revalidateLogic,
  useAppForm,
  useFieldContext,
} from '@/shared/ui/components/app-form';
import { Link } from '@/shared/ui/components/link';
import { useRouter } from '@/shared/ui/hooks/use-router';

/** CodeMirror stays out of the page's bundle until the form is opened. */
const JsonEditor = lazy(() =>
  import('@/shared/ui/components/json-editor').then((module) => ({
    default: module.JsonEditor,
  })),
);

/** Sentry's own default: a 2xx answer. */
const ASSERTION_PLACEHOLDER = `{
  "root": {
    "op": "and",
    "children": [
      { "op": "status_code_check", "operator": { "cmp": "greater_than" }, "value": 199 },
      { "op": "status_code_check", "operator": { "cmp": "less_than" }, "value": 300 }
    ]
  }
}`;

/** Same height and frame as the editor, so the form does not jump when the chunk lands. */
function EditorSkeleton() {
  return (
    <Skeleton className="h-[14.5rem] rounded-md border border-border-field" />
  );
}

/** Creates an uptime monitor, or edits one. */
export function UptimeForm({
  projectId,
  monitor,
}: {
  projectId: number;
  /** Absent when creating. */
  monitor?: UptimeMonitorResponse;
}) {
  const t = useTranslations('uptime');
  const globalT = useTranslations();
  const router = useRouter();
  const create = useMutation(uptimeMutations.create(projectId));
  const update = useMutation(uptimeMutations.update(projectId));
  const isPending = create.isPending || update.isPending;

  const schema = useMemo(() => uptimeFormSchema(t), [t]);
  const form = useAppForm({
    defaultValues: monitor ? formFromMonitor(monitor) : DEFAULT_UPTIME_FORM,
    validationLogic: revalidateLogic(),
    validators: { onDynamic: schema },
    onSubmit: ({ value }) => onSubmit(value),
  });

  const cancelHref = monitor
    ? uptimeHref(projectId, monitor.id)
    : uptimeListHref(projectId);

  function onSubmit(data: UptimeFormData) {
    const input = inputFromForm(data);
    const callbacks = {
      onError: (error: ApiError) => {
        const applied = applyServerFieldErrors(form, error.error, {
          // The server blames `config` as a whole, for a reason no single
          // field shows (a header to send again, a timeout out of range):
          // its own message goes to the toast, not onto the URL.
          messages:
            error.error.kind === 'validation'
              ? { config: { invalid: error.error.message } }
              : {},
          labels: {
            name: t('form.name'),
            url: t('form.url'),
            environment: t('form.environment'),
          },
          t: globalT,
        });
        if (applied.formLevel) {
          toast.error(t('form.saveFailed'), { description: applied.formLevel });
        }
      },
      onSuccess: (saved: UptimeMonitorResponse) => {
        toast.success(t(monitor ? 'form.saved' : 'form.created'));
        router.push(uptimeHref(projectId, saved.id));
      },
    };
    if (monitor) {
      update.mutate({ id: monitor.id, body: input }, callbacks);
    } else {
      create.mutate(input, callbacks);
    }
  }

  return (
    <form.AppForm>
      <form.Form className="max-w-3xl space-y-10">
        <Section title={t('form.sectionMonitor')}>
          <div className="grid items-start gap-5 sm:grid-cols-2">
            <form.AppField name="name">
              {(field) => (
                <field.TextField
                  label={t('form.name')}
                  placeholder={t('form.namePlaceholder')}
                  autoComplete="off"
                  disabled={isPending}
                />
              )}
            </form.AppField>
            <form.AppField name="environment">
              {(field) => (
                <field.TextField
                  label={t('form.environment')}
                  autoComplete="off"
                  disabled={isPending}
                />
              )}
            </form.AppField>
          </div>
        </Section>

        <Section title={t('form.sectionRequest')}>
          <div className="space-y-5">
            <div className="grid items-start gap-5 sm:grid-cols-[8rem_minmax(0,1fr)]">
              <form.AppField name="method">
                {(field) => (
                  <field.Item label={t('form.method')}>
                    <Select
                      value={field.state.value}
                      items={Object.fromEntries(METHODS.map((m) => [m, m]))}
                      onValueChange={(method) => field.handleChange(method)}
                      disabled={isPending}
                      aria-label={t('form.method')}
                    >
                      {METHODS.map((method) => (
                        <SelectItem key={method} value={method}>
                          {method}
                        </SelectItem>
                      ))}
                    </Select>
                  </field.Item>
                )}
              </form.AppField>
              <form.AppField name="url">
                {(field) => (
                  <field.TextField
                    label={t('form.url')}
                    placeholder="https://example.com/health"
                    autoComplete="off"
                    disabled={isPending}
                  />
                )}
              </form.AppField>
            </div>
            <form.Field name="headers">
              {(field) => (
                <div className="space-y-2">
                  <p className="text-fg text-label">{t('form.headers')}</p>
                  {field.state.value.map((header, i) => (
                    <div
                      // Rows have no identity beyond their position.
                      // react-doctor-disable-next-line react-doctor/no-array-index-as-key
                      key={i}
                      className="flex items-center gap-2"
                    >
                      <Input
                        aria-label={t('form.headerName')}
                        placeholder={t('form.headerName')}
                        className="font-mono"
                        value={header.name}
                        disabled={isPending}
                        onChange={(e) =>
                          field.replaceValue(i, {
                            ...header,
                            name: e.target.value,
                          })
                        }
                      />
                      <Input
                        aria-label={t('form.headerValue')}
                        placeholder={t('form.headerValue')}
                        className="font-mono"
                        value={header.value}
                        disabled={isPending}
                        onChange={(e) =>
                          field.replaceValue(i, {
                            ...header,
                            value: e.target.value,
                          })
                        }
                      />
                      <Button
                        variant="ghost"
                        icon={RemoveIcon}
                        aria-label={t('form.removeHeader')}
                        disabled={isPending}
                        onClick={() => field.removeValue(i)}
                      />
                    </div>
                  ))}
                  <Button
                    size="sm"
                    icon={NewIcon}
                    disabled={isPending}
                    onClick={() => field.pushValue({ name: '', value: '' })}
                  >
                    {t('form.addHeader')}
                  </Button>
                  {fieldErrorText(field.state.meta.errors) ? (
                    <p className="text-danger-fg text-hint">
                      {fieldErrorText(field.state.meta.errors)}
                    </p>
                  ) : null}
                </div>
              )}
            </form.Field>
            <form.AppField name="body">
              {(field) => (
                <field.Item label={t('form.body')} hint={t('form.bodyHint')}>
                  <Textarea
                    className="font-mono"
                    rows={3}
                    name={field.name}
                    value={field.state.value}
                    disabled={isPending}
                    onBlur={field.handleBlur}
                    onChange={(e) => field.handleChange(e.target.value)}
                  />
                </field.Item>
              )}
            </form.AppField>
            <form.AppField name="assertion">
              {(field) => (
                <field.Item
                  label={t('form.assertion')}
                  hint={t('form.assertionHint')}
                >
                  <AssertionEditor disabled={isPending} />
                </field.Item>
              )}
            </form.AppField>
          </div>
        </Section>

        <Section title={t('form.sectionSchedule')}>
          <div className="grid items-start gap-5 sm:grid-cols-2">
            <form.AppField name="interval_seconds">
              {(field) => (
                <field.Item label={t('form.interval')}>
                  <Select
                    value={String(field.state.value)}
                    items={Object.fromEntries(
                      INTERVALS.map((s) => [String(s), t(`intervals.${s}`)]),
                    )}
                    onValueChange={(value) =>
                      field.handleChange(
                        Number(value) as UptimeFormData['interval_seconds'],
                      )
                    }
                    disabled={isPending}
                    aria-label={t('form.interval')}
                  >
                    {INTERVALS.map((s) => (
                      <SelectItem key={s} value={String(s)}>
                        {t(`intervals.${s}`)}
                      </SelectItem>
                    ))}
                  </Select>
                </field.Item>
              )}
            </form.AppField>
            {(
              [
                ['timeout_ms', 'timeout', 'msSuffix'],
                ['downtime_threshold', 'downtimeThreshold', 'checksSuffix'],
                ['recovery_threshold', 'recoveryThreshold', 'checksSuffix'],
              ] as const
            ).map(([name, label, suffix]) => (
              <form.AppField key={name} name={name}>
                {(field) => (
                  <field.Item
                    label={t(`form.${label}`)}
                    hint={t(`form.${label}Hint`)}
                  >
                    <div className="flex items-center gap-2">
                      <NumberInput disabled={isPending} />
                      <span className="text-meta text-fg-subtle">
                        {t(`form.${suffix}`)}
                      </span>
                    </div>
                  </field.Item>
                )}
              </form.AppField>
            ))}
            <form.AppField name="trace_sampling">
              {(field) => (
                <field.Item
                  label={t('form.traceSampling')}
                  hint={t('form.traceSamplingHint')}
                >
                  <Switch
                    checked={field.state.value}
                    onCheckedChange={field.handleChange}
                    disabled={isPending}
                    aria-label={t('form.traceSampling')}
                  />
                </field.Item>
              )}
            </form.AppField>
          </div>
        </Section>

        <div className="flex items-center justify-end gap-2 border-border-subtle border-t pt-6">
          <Button variant="secondary" render={<Link href={cancelHref} />}>
            {t('form.cancel')}
          </Button>
          <Button variant="primary" type="submit" loading={isPending}>
            {t(monitor ? 'form.save' : 'form.create')}
          </Button>
        </div>
        <form.RootError />
      </form.Form>
    </form.AppForm>
  );
}

/** The form's layout with its fields still to come. */
export function UptimeFormSkeleton() {
  const t = useTranslations('uptime');
  const field = (key: number) => (
    <div key={key} className="flex flex-col gap-2">
      <Skeleton className="h-3.5 w-24" />
      <Skeleton className="h-control-lg w-full" />
    </div>
  );
  return (
    <div className="max-w-3xl space-y-10">
      <Section title={t('form.sectionMonitor')}>
        <div className="grid items-start gap-5 sm:grid-cols-2">
          {[0, 1].map(field)}
        </div>
      </Section>
      <Section title={t('form.sectionRequest')}>
        <div className="grid items-start gap-5">{[0, 1].map(field)}</div>
      </Section>
      <Section title={t('form.sectionSchedule')}>
        <div className="grid items-start gap-5 sm:grid-cols-2">
          {[0, 1, 2, 3].map(field)}
        </div>
      </Section>
    </div>
  );
}

function Section({
  title,
  children,
}: {
  title: string;
  children: React.ReactNode;
}) {
  return (
    <section className="space-y-4">
      <h2 className="text-card-title text-fg">{title}</h2>
      {children}
    </section>
  );
}

/** The assertion, in the shared JSON editor, bound to its form field. */
function AssertionEditor({ disabled }: { disabled: boolean }) {
  const t = useTranslations('uptime');
  const field = useFieldContext<string>();
  return (
    <Suspense fallback={<EditorSkeleton />}>
      <JsonEditor
        value={field.state.value}
        onChange={field.handleChange}
        onBlur={field.handleBlur}
        disabled={disabled}
        invalid={fieldErrorText(field.state.meta.errors) !== undefined}
        placeholder={ASSERTION_PLACEHOLDER}
        ariaLabel={t('form.assertion')}
        formatLabel={t('form.format')}
      />
    </Suspense>
  );
}

function NumberInput({ disabled }: { disabled: boolean }) {
  const field = useFieldContext<number>();
  return (
    <Input
      type="number"
      inputMode="numeric"
      min={1}
      disabled={disabled}
      boxClassName="w-28"
      className="tabular-nums"
      name={field.name}
      onBlur={field.handleBlur}
      value={Number.isNaN(field.state.value) ? '' : field.state.value}
      onChange={(event) => field.handleChange(event.target.valueAsNumber)}
      invalid={fieldErrorText(field.state.meta.errors) !== undefined}
    />
  );
}

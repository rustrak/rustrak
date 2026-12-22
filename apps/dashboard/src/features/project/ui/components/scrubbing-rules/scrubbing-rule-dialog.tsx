import {
  Button,
  Checkbox,
  Dialog,
  DialogBody,
  DialogClose,
  DialogFooter,
  DialogHeader,
  Select,
  SelectItem,
} from '@rustrak/ui';
import { z } from 'zod';
import {
  COMMON_SELECTORS,
  type EditableRule,
  type Fault,
  hasCaptureGroups,
  METHODS,
  RULE_TYPES,
  ruleFromForm,
} from '@/features/project/model/scrubbing-rules';
import { useTranslations } from '@/shared/i18n/use-translations';
import { setServerErrors } from '@/shared/lib/form-errors';
import {
  fieldErrorText,
  revalidateLogic,
  useAppForm,
} from '@/shared/ui/components/app-form';
import { EventIdField, useEventSelectors } from './event-id-field';
import { type SelectorOption, SourceField } from './source-field';

const BLANK: Omit<EditableRule, 'kind'> = {
  method: 'mask',
  type: 'creditcard',
  source: '',
  pattern: '',
  replaceCaptured: false,
  placeholder: '',
};

/**
 * A rule, new or changed, as Sentry's "Add / Edit Advanced Data Scrubbing
 * Rule" dialog: what to do, to which data, where. An event id completes
 * the selector from that event's own fields.
 */
export function ScrubbingRuleDialog({
  projectId,
  rule,
  onSave,
  onClose,
}: {
  projectId: number;
  /** Absent when adding. */
  rule?: EditableRule;
  /** Saves it; resolves to why the server refused it, if it did. */
  onSave: (rule: EditableRule) => Promise<Fault | string | undefined>;
  onClose: () => void;
}) {
  const t = useTranslations('projects.scrubbingRules');
  const event = useEventSelectors(projectId);

  const schema = z
    .object({
      method: z.enum(METHODS),
      type: z.enum(RULE_TYPES),
      source: z.string().trim().min(1, t('form.required')),
      pattern: z.string(),
      replaceCaptured: z.boolean(),
      placeholder: z.string(),
    })
    .superRefine((value, ctx) => {
      if (value.type === 'pattern' && !value.pattern.trim()) {
        ctx.addIssue({
          code: 'custom',
          path: ['pattern'],
          message: t('form.required'),
        });
      }
    });

  const form = useAppForm({
    defaultValues: { ...BLANK, ...rule },
    validationLogic: revalidateLogic(),
    validators: { onDynamic: schema },
    onSubmit: async ({ value }) => {
      const fault = await onSave(ruleFromForm(value, rule));
      if (typeof fault === 'string') setServerErrors(form, { form: fault });
      else if (fault) {
        setServerErrors(form, {
          fields: { [fault.field]: faultMessage(fault) },
        });
      }
    },
  });

  const faultMessage = (fault: Fault) => {
    if ('tooLarge' in fault) return t('errors.patternTooLarge');
    const key = fault.field === 'source' ? 'errors.source' : 'errors.pattern';
    return t(key, { reason: fault.reason });
  };

  const suggestions = event.suggestions;
  const options: SelectorOption[] =
    suggestions.length > 0
      ? suggestions.map((s) => ({ value: s.value, description: s.examples[0] }))
      : COMMON_SELECTORS.map(([value, key]) => ({
          value,
          description: t(`selectors.${key}`),
        }));

  const methodLabels = Object.fromEntries(
    METHODS.map((m) => [m, t(`methods.${m}.label`)]),
  );
  const typeLabels = Object.fromEntries(
    RULE_TYPES.map((type) => [type, t(`types.${type}`)]),
  );

  return (
    <Dialog open onOpenChange={(open) => !open && onClose()} size="lg">
      <form.AppForm>
        <form.Form>
          <DialogHeader
            title={t(rule ? 'form.editTitle' : 'form.addTitle')}
            description={t('form.description')}
          />
          <DialogBody>
            <div className="grid items-start gap-5 sm:grid-cols-2">
              <form.AppField name="method">
                {(field) => (
                  <field.Item
                    label={t('form.method')}
                    hint={t(`methods.${field.state.value}.description`)}
                  >
                    <Select
                      value={field.state.value}
                      items={methodLabels}
                      aria-label={t('form.method')}
                      onValueChange={(next) =>
                        field.handleChange(next as EditableRule['method'])
                      }
                    >
                      {METHODS.map((m) => (
                        <SelectItem key={m} value={m}>
                          {methodLabels[m]}
                        </SelectItem>
                      ))}
                    </Select>
                  </field.Item>
                )}
              </form.AppField>
              <form.AppField name="type">
                {(field) => (
                  <field.Item label={t('form.type')}>
                    <Select
                      value={field.state.value}
                      items={typeLabels}
                      aria-label={t('form.type')}
                      onValueChange={(next) =>
                        field.handleChange(next as EditableRule['type'])
                      }
                    >
                      {RULE_TYPES.map((type) => (
                        <SelectItem key={type} value={type}>
                          {typeLabels[type]}
                        </SelectItem>
                      ))}
                    </Select>
                  </field.Item>
                )}
              </form.AppField>

              <form.Subscribe selector={(state) => state.values.method}>
                {(method) =>
                  method === 'replace' ? (
                    <form.AppField name="placeholder">
                      {(field) => (
                        <field.TextField
                          className="sm:col-span-2"
                          label={t('form.placeholder')}
                          hint={t('form.placeholderHint')}
                          placeholder="[Filtered]"
                        />
                      )}
                    </form.AppField>
                  ) : null
                }
              </form.Subscribe>

              <form.Subscribe selector={(state) => state.values.type}>
                {(type) =>
                  type === 'pattern' ? (
                    <>
                      <form.AppField name="pattern">
                        {(field) => (
                          <field.TextField
                            className="sm:col-span-2 [&_input]:font-mono"
                            label={t('form.pattern')}
                            hint={t('form.patternHint')}
                            placeholder="[a-zA-Z0-9]+"
                            required
                          />
                        )}
                      </form.AppField>
                      <form.Subscribe
                        selector={(state) => state.values.pattern ?? ''}
                      >
                        {(pattern) => (
                          <form.AppField name="replaceCaptured">
                            {(field) => (
                              <label className="flex items-center gap-2 text-sm sm:col-span-2">
                                <Checkbox
                                  aria-label={t('form.replaceCaptured')}
                                  checked={
                                    !!field.state.value &&
                                    hasCaptureGroups(pattern)
                                  }
                                  disabled={!hasCaptureGroups(pattern)}
                                  onCheckedChange={(checked) =>
                                    field.handleChange(checked)
                                  }
                                />
                                {hasCaptureGroups(pattern)
                                  ? t('form.replaceCaptured')
                                  : t('form.noCaptureGroups')}
                              </label>
                            )}
                          </form.AppField>
                        )}
                      </form.Subscribe>
                    </>
                  ) : null
                }
              </form.Subscribe>

              <form.AppField name="source">
                {(field) => (
                  <field.Item
                    className="sm:col-span-2"
                    label={t('form.source')}
                    hint={t('form.sourceHint')}
                    required
                  >
                    <SourceField
                      value={field.state.value}
                      onChange={field.handleChange}
                      onBlur={field.handleBlur}
                      options={options}
                      placeholder={t('form.sourcePlaceholder')}
                      invalid={
                        fieldErrorText(field.state.meta.errors) !== undefined
                      }
                    />
                  </field.Item>
                )}
              </form.AppField>

              <EventIdField {...event} />
            </div>
            <form.RootError className="mt-4" />
          </DialogBody>
          <DialogFooter>
            <DialogClose
              render={
                <Button variant="secondary" aria-label={t('form.cancel')} />
              }
            >
              {t('form.cancel')}
            </DialogClose>
            <form.Subscribe selector={(state) => state.isSubmitting}>
              {(isSubmitting) => (
                <Button variant="primary" type="submit" loading={isSubmitting}>
                  {t('form.save')}
                </Button>
              )}
            </form.Subscribe>
          </DialogFooter>
        </form.Form>
      </form.AppForm>
    </Dialog>
  );
}

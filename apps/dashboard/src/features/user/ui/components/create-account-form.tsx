import {
  Button,
  DialogBody,
  DialogFooter,
  DialogHeader,
  Select,
  SelectItem,
} from '@rustrak/ui';
import { useMutation } from '@tanstack/react-query';
import { toast } from 'sonner';
import { z } from 'zod';
import { userMutations } from '@/features/user/api/mutations';
import { createAheadBody } from '@/features/user/model/sso';
import { useTranslations } from '@/shared/i18n/use-translations';
import { applyServerFieldErrors } from '@/shared/lib/form-errors';
import { revalidateLogic, useAppForm } from '@/shared/ui/components/app-form';

const schema = (emailInvalid: string) =>
  z.object({
    email: z.email(emailInvalid),
    role: z.enum(['member', 'admin']),
    subject: z.string(),
  });

type CreateAccountData = z.infer<ReturnType<typeof schema>>;

const DEFAULTS: CreateAccountData = { email: '', role: 'member', subject: '' };

interface CreateAccountFormProps {
  /** Only an owner creates an owner. */
  isOwner: boolean;
  /** The provider's label, so the dialog names who will sign them in. */
  providerName: string;
  /** Closes the dialog. */
  onDone: () => void;
}

/**
 * Create an account that signs in through SSO only: no password, no invite
 * link. The contents of a dialog.
 */
export function CreateAccountForm({
  isOwner,
  providerName,
  onDone,
}: CreateAccountFormProps) {
  const t = useTranslations('user');
  const globalT = useTranslations();
  const create = useMutation(userMutations.createAhead());
  const isPending = create.isPending;

  const form = useAppForm({
    defaultValues: DEFAULTS,
    validationLogic: revalidateLogic(),
    validators: { onDynamic: schema(globalT('auth.form.emailInvalid')) },
    onSubmit: ({ value }) =>
      create.mutate(
        createAheadBody({
          email: value.email,
          admin: value.role === 'admin',
          subject: value.subject,
        }),
        {
          onError: (error) => {
            const applied = applyServerFieldErrors(form, error.error, {
              labels: {
                email: t('invite.fieldEmail'),
                role: t('invite.roleLabel'),
                subject: t('createAccount.fieldSubject'),
              },
              map: { sso_subject: 'subject' },
              t: globalT,
            });
            if (applied.formLevel) {
              toast.error(t('toast.accountFailed'), {
                description: applied.formLevel,
              });
            }
          },
          onSuccess: (user) => {
            onDone();
            toast.success(t('toast.accountCreated'), {
              description: t('toast.accountCreatedHint', {
                email: user.email,
                provider: providerName,
              }),
            });
          },
        },
      ),
  });

  const roleItems = {
    member: t('roles.member'),
    ...(isOwner ? { admin: t('roles.admin') } : {}),
  };

  return (
    <form.AppForm>
      <form.Form>
        <DialogHeader
          title={t('createAccount.title')}
          description={t('createAccount.description', {
            provider: providerName,
          })}
        />
        <DialogBody className="flex flex-col gap-4">
          <form.AppField name="email">
            {(field) => (
              <field.TextField
                label={t('invite.emailLabel')}
                type="email"
                placeholder={globalT('auth.form.emailPlaceholder')}
                autoComplete="off"
                autoFocus
                disabled={isPending}
              />
            )}
          </form.AppField>
          <form.AppField name="role">
            {(field) => (
              <field.Item label={t('invite.roleLabel')}>
                <Select
                  value={field.state.value}
                  onValueChange={(value) =>
                    field.handleChange(value as CreateAccountData['role'])
                  }
                  disabled={isPending}
                  aria-label={t('invite.roleLabel')}
                  items={roleItems}
                >
                  {Object.entries(roleItems).map(([value, label]) => (
                    <SelectItem key={value} value={value}>
                      {label}
                    </SelectItem>
                  ))}
                </Select>
              </field.Item>
            )}
          </form.AppField>
          <form.AppField name="subject">
            {(field) => (
              <field.TextField
                label={t('createAccount.subjectLabel')}
                hint={t('createAccount.subjectHint', {
                  provider: providerName,
                })}
                autoComplete="off"
                disabled={isPending}
              />
            )}
          </form.AppField>
          <form.RootError />
        </DialogBody>
        <DialogFooter>
          <Button variant="secondary" onClick={onDone} disabled={isPending}>
            {t('cancel')}
          </Button>
          <Button type="submit" variant="primary" loading={isPending}>
            {t('createAccount.submit')}
          </Button>
        </DialogFooter>
      </form.Form>
    </form.AppForm>
  );
}

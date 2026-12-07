import { Button, Field, FieldLabel, Input, Text } from '@rustrak/ui';
import { useMutation } from '@tanstack/react-query';
import { useState } from 'react';
import { z } from 'zod';
import { userMutations } from '@/features/user/api/mutations';
import { useTranslations } from '@/shared/i18n/use-translations';
import { setServerErrors } from '@/shared/lib/form-errors';
import { revalidateLogic, useAppForm } from '@/shared/ui/components/app-form';
import { Link } from '@/shared/ui/components/link';
import { useRouter } from '@/shared/ui/hooks/use-router';

type LinkFormData = { password: string; code: string };

export function LinkAccountForm({
  email,
  provider,
}: {
  email: string;
  provider: string;
}) {
  const t = useTranslations('auth');
  const router = useRouter();
  const confirm = useMutation(userMutations.confirmSsoLink());
  // Still busy once it signed in: the browser is on its way in.
  const isPending =
    confirm.isPending || (confirm.isSuccess && !confirm.data.twoFactorRequired);
  // The account has two-factor sign-in: the password was right, and the
  // link waits for a code too.
  const [needsCode, setNeedsCode] = useState(false);

  const form = useAppForm({
    defaultValues: { password: '', code: '' } as LinkFormData,
    validationLogic: revalidateLogic(),
    validators: {
      onDynamic: z.object({
        password: z.string().min(1, t('link.passwordRequired')),
        code: needsCode
          ? z.string().trim().min(1, t('twoFactor.codeRequired'))
          : z.string(),
      }),
    },
    onSubmit: ({ value }) => {
      const code = needsCode ? value.code.trim() : undefined;
      confirm.mutate(
        { password: value.password, code },
        {
          onSuccess: ({ twoFactorRequired }) => {
            if (twoFactorRequired) setNeedsCode(true);
            else router.push('/');
          },
          onError: ({ error }) => {
            // Only a wrong password or code is a verdict on a field;
            // everything else, including an identity already linked
            // elsewhere, goes under the form.
            if (error.kind === 'unauthenticated') {
              setServerErrors(form, {
                fields: needsCode
                  ? { code: t('twoFactor.invalidCode') }
                  : { password: t('link.invalidPassword') },
              });
              return;
            }
            setServerErrors(form, {
              form:
                error.kind === 'conflict'
                  ? t('link.alreadyLinked', { provider })
                  : t('link.failure'),
            });
          },
        },
      );
    },
  });

  return (
    <div className="flex flex-col gap-6">
      <div className="flex flex-col gap-1">
        <h1 className="text-fg text-page-title">{t('link.title')}</h1>
        <Text render={<p />} tone="muted">
          {needsCode
            ? t('twoFactor.subtitle')
            : t('link.description', { email, provider })}
        </Text>
      </div>

      <Field>
        <FieldLabel>{t('link.emailLabel')}</FieldLabel>
        <Input value={email} readOnly disabled />
      </Field>

      <form.AppForm>
        <form.Form className="flex flex-col gap-4">
          <form.AppField name="password">
            {(field) => (
              <field.TextField
                label={t('link.passwordLabel')}
                type="password"
                placeholder={t('link.passwordPlaceholder')}
                autoComplete="current-password"
                disabled={isPending || needsCode}
              />
            )}
          </form.AppField>

          {needsCode && (
            <>
              <form.AppField name="code">
                {(field) => (
                  <field.TextField
                    label={t('twoFactor.codeLabel')}
                    placeholder="123456"
                    autoComplete="one-time-code"
                    autoFocus
                    disabled={isPending}
                  />
                )}
              </form.AppField>
              <Text variant="hint" tone="muted" render={<p />}>
                {t('twoFactor.recoveryHint')}
              </Text>
            </>
          )}

          <form.RootError />

          <Button
            type="submit"
            variant="primary"
            size="lg"
            className="mt-2 w-full"
            loading={isPending}
          >
            {isPending ? t('link.submitting') : t('link.submit')}
          </Button>
        </form.Form>
      </form.AppForm>

      <Button
        variant="ghost"
        size="lg"
        className="w-full"
        render={<Link href="/login" />}
      >
        {t('link.cancel')}
      </Button>
    </div>
  );
}

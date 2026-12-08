import type { TwoFactorSetupResponse } from '@rustrak/client';
import {
  Button,
  CopyIcon,
  Dialog,
  DialogBody,
  DialogClose,
  DialogFooter,
  DialogHeader,
  SelectedIcon,
  SettingRow,
  Skeleton,
  Text,
} from '@rustrak/ui';
import { useMutation, useQuery } from '@tanstack/react-query';
import { useState } from 'react';
import { toast } from 'sonner';
import { encode } from 'uqr';
import { useFormatter } from 'use-intl';
import { z } from 'zod';
import { userMutations } from '@/features/user/api/mutations';
import { userQueries } from '@/features/user/api/queries';
import type { ApiError } from '@/shared/api/query';
import { useTranslations } from '@/shared/i18n/use-translations';
import { applyServerFieldErrors } from '@/shared/lib/form-errors';
import { revalidateLogic, useAppForm } from '@/shared/ui/components/app-form';
import { QueryState } from '@/shared/ui/components/query-state';
import { useCopy } from '@/shared/ui/hooks/use-copy';

type SettingsTranslator = ReturnType<typeof useTranslations<'settings'>>;

/** The `otpauth://` URI as a QR code, drawn from its modules. */
function QrCode({ value, label }: { value: string; label: string }) {
  const { size, data } = encode(value, { border: 2 });
  return (
    <svg
      viewBox={`0 0 ${size} ${size}`}
      className="size-36 shrink-0 rounded-md bg-white p-1"
      shapeRendering="crispEdges"
      role="img"
      aria-label={label}
    >
      <title>{label}</title>
      {data.flatMap((row, y) =>
        row.map((dark, x) =>
          dark ? (
            <rect key={`${x}-${y}`} x={x} y={y} width={1} height={1} />
          ) : null,
        ),
      )}
    </svg>
  );
}

/** The recovery codes, shown once, with a way to keep them. */
function RecoveryCodes({ codes }: { codes: string[] }) {
  const t = useTranslations('settings');
  const { copied, copy } = useCopy();
  const text = codes.join('\n');

  const download = () => {
    const url = URL.createObjectURL(
      new Blob([`${text}\n`], { type: 'text/plain' }),
    );
    const link = document.createElement('a');
    link.href = url;
    link.download = 'rustrak-recovery-codes.txt';
    link.click();
    // Not at once: some browsers start the download after `click` returns.
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  };

  return (
    <div className="flex flex-col gap-3">
      <Text render={<p />} tone="muted">
        {t('account.twoFactor.recoveryCodesDescription')}
      </Text>
      <ul
        className="grid grid-cols-2 gap-x-6 gap-y-1 rounded-md bg-surface-chip p-3 font-mono text-value text-fg"
        aria-label={t('account.twoFactor.recoveryCodesTitle')}
      >
        {codes.map((code) => (
          <li key={code}>{code}</li>
        ))}
      </ul>
      <div className="flex gap-2">
        <Button
          type="button"
          variant="secondary"
          icon={copied ? SelectedIcon : CopyIcon}
          onClick={() => copy(text, t('account.twoFactor.copied'))}
        >
          {t('account.twoFactor.copy')}
        </Button>
        <Button type="button" variant="secondary" onClick={download}>
          {t('account.twoFactor.download')}
        </Button>
      </div>
    </div>
  );
}

/**
 * A dialog's password field. `submit` gets the password once it validates,
 * and a callback that puts the server's refusal on the field.
 */
function usePasswordForm(
  t: SettingsTranslator,
  globalT: ReturnType<typeof useTranslations>,
  submit: (password: string, onWrong: (error: ApiError) => void) => void,
) {
  const form = useAppForm({
    defaultValues: { password: '' },
    validationLogic: revalidateLogic(),
    validators: {
      onDynamic: z.object({
        password: z.string().min(1, t('account.password.currentRequired')),
      }),
    },
    onSubmit: ({ value }) =>
      submit(value.password, (error) =>
        applyServerFieldErrors(form, error.error, {
          labels: { password: t('account.password.current') },
          messages: {
            password: { incorrect: t('account.password.incorrect') },
          },
          t: globalT,
        }),
      ),
  });
  return form;
}

type Step =
  | { name: 'password' }
  | { name: 'scan'; setup: TwoFactorSetupResponse }
  | { name: 'codes'; codes: string[] };

/**
 * Turning it on: password, then the QR code and a first code, then the
 * recovery codes. Stays mounted once it is on, without its button, so the
 * status refetch does not take the recovery codes off the screen.
 */
function EnableDialog({ showTrigger }: { showTrigger: boolean }) {
  const t = useTranslations('settings');
  const globalT = useTranslations();
  const [open, setOpen] = useState(false);
  const [step, setStep] = useState<Step>({ name: 'password' });
  const setup = useMutation(userMutations.setupTwoFactor());
  const enable = useMutation(userMutations.enableTwoFactor());
  const { copied, copy } = useCopy();
  const isPending = setup.isPending || enable.isPending;

  const passwordForm = usePasswordForm(t, globalT, (password, onWrong) =>
    setup.mutate(password, {
      onSuccess: (answer) => setStep({ name: 'scan', setup: answer }),
      onError: onWrong,
    }),
  );

  const codeForm = useAppForm({
    defaultValues: { code: '' },
    validationLogic: revalidateLogic(),
    validators: {
      onDynamic: z.object({
        code: z
          .string()
          .trim()
          .regex(/^\d{6}$/, t('account.twoFactor.codeInvalid')),
      }),
    },
    onSubmit: ({ value }) =>
      enable.mutate(value.code.trim(), {
        onSuccess: (codes) => {
          setStep({ name: 'codes', codes });
          toast.success(t('account.twoFactor.enabled'));
        },
        onError: (error) =>
          applyServerFieldErrors(codeForm, error.error, {
            labels: { code: t('account.twoFactor.codeLabel') },
            messages: {
              code: { incorrect: t('account.twoFactor.codeIncorrect') },
            },
            t: globalT,
          }),
      }),
  });

  // Nothing typed or shown survives the dialog closing.
  const close = () => {
    passwordForm.reset();
    codeForm.reset();
    setup.reset();
    enable.reset();
    setStep({ name: 'password' });
    setOpen(false);
  };
  const onOpenChange = (next: boolean) => {
    if (next) setOpen(true);
    else if (!isPending) close();
  };

  return (
    <>
      {showTrigger && (
        <Button onClick={() => setOpen(true)}>
          {t('account.twoFactor.enable')}
        </Button>
      )}
      <Dialog open={open} onOpenChange={onOpenChange} size="md">
        {step.name === 'password' && (
          <>
            <DialogHeader
              title={t('account.twoFactor.enable')}
              description={t('account.twoFactor.passwordDescription')}
            />
            <passwordForm.AppForm>
              <passwordForm.Form className="flex min-h-0 flex-col">
                <DialogBody className="flex flex-col gap-4">
                  <passwordForm.AppField name="password">
                    {(field) => (
                      <field.PasswordField
                        label={t('account.password.current')}
                        autoComplete="current-password"
                        disabled={isPending}
                      />
                    )}
                  </passwordForm.AppField>
                  <passwordForm.RootError />
                </DialogBody>
                <DialogFooter>
                  <DialogClose
                    disabled={isPending}
                    render={
                      <Button variant="secondary">
                        {t('account.password.cancel')}
                      </Button>
                    }
                  />
                  <Button type="submit" variant="primary" loading={isPending}>
                    {t('account.twoFactor.continue')}
                  </Button>
                </DialogFooter>
              </passwordForm.Form>
            </passwordForm.AppForm>
          </>
        )}

        {step.name === 'scan' && (
          <>
            <DialogHeader
              title={t('account.twoFactor.scanTitle')}
              description={t('account.twoFactor.scanDescription')}
            />
            <codeForm.AppForm>
              <codeForm.Form className="flex min-h-0 flex-col">
                <DialogBody className="flex flex-col gap-5">
                  <div className="flex items-center gap-4 rounded-lg border border-border-subtle bg-surface-chip p-3 max-sm:flex-col max-sm:items-start">
                    <QrCode
                      value={step.setup.otpauth_uri}
                      label={t('account.twoFactor.qrLabel')}
                    />
                    <div className="flex min-w-0 flex-col items-start gap-2">
                      <Text variant="hint" tone="muted" render={<p />}>
                        {t('account.twoFactor.manualEntry')}
                      </Text>
                      {/* In fours, as authenticator apps print it; copied whole. */}
                      <code className="font-mono text-fg text-value leading-relaxed">
                        {step.setup.secret.match(/.{1,4}/g)?.join(' ')}
                      </code>
                      <Button
                        type="button"
                        variant="secondary"
                        size="sm"
                        icon={copied ? SelectedIcon : CopyIcon}
                        onClick={() =>
                          copy(step.setup.secret, t('account.twoFactor.copied'))
                        }
                      >
                        {t('account.twoFactor.copySecret')}
                      </Button>
                    </div>
                  </div>
                  <div className="w-full">
                    <codeForm.AppField name="code">
                      {(field) => (
                        <field.TextField
                          label={t('account.twoFactor.codeLabel')}
                          placeholder="123456"
                          autoComplete="one-time-code"
                          inputMode="numeric"
                          autoFocus
                          disabled={isPending}
                        />
                      )}
                    </codeForm.AppField>
                  </div>
                  <codeForm.RootError />
                </DialogBody>
                <DialogFooter>
                  <DialogClose
                    disabled={isPending}
                    render={
                      <Button variant="secondary">
                        {t('account.password.cancel')}
                      </Button>
                    }
                  />
                  <Button type="submit" variant="primary" loading={isPending}>
                    {t('account.twoFactor.verify')}
                  </Button>
                </DialogFooter>
              </codeForm.Form>
            </codeForm.AppForm>
          </>
        )}

        {step.name === 'codes' && (
          <>
            <DialogHeader title={t('account.twoFactor.recoveryCodesTitle')} />
            <DialogBody>
              <RecoveryCodes codes={step.codes} />
            </DialogBody>
            <DialogFooter>
              <Button variant="primary" onClick={close}>
                {t('account.twoFactor.done')}
              </Button>
            </DialogFooter>
          </>
        )}
      </Dialog>
    </>
  );
}

/** A button whose dialog asks for the password, then does `action`. */
function PasswordActionDialog({
  label,
  title,
  description,
  danger,
  action,
}: {
  label: string;
  /** The dialog's title; the button's label when absent. */
  title?: string;
  description: string;
  danger?: boolean;
  /** `regenerate` shows the new codes; `disable` closes with a toast. */
  action: 'regenerate' | 'disable';
}) {
  const t = useTranslations('settings');
  const globalT = useTranslations();
  const [open, setOpen] = useState(false);
  const [codes, setCodes] = useState<string[] | null>(null);
  const regenerate = useMutation(userMutations.regenerateRecoveryCodes());
  const disable = useMutation(userMutations.disableTwoFactor());
  const isPending = regenerate.isPending || disable.isPending;

  const form = usePasswordForm(t, globalT, (password, onWrong) => {
    if (action === 'regenerate') {
      regenerate.mutate(password, { onSuccess: setCodes, onError: onWrong });
    } else {
      disable.mutate(password, {
        onSuccess: () => {
          close();
          toast.success(t('account.twoFactor.disabled'));
        },
        onError: onWrong,
      });
    }
  });

  const close = () => {
    form.reset();
    setCodes(null);
    setOpen(false);
  };
  const onOpenChange = (next: boolean) => {
    if (next) setOpen(true);
    else if (!isPending) close();
  };

  return (
    <>
      <Button
        variant={danger ? 'danger' : undefined}
        onClick={() => setOpen(true)}
      >
        {label}
      </Button>
      <Dialog open={open} onOpenChange={onOpenChange} size="md">
        {codes ? (
          <>
            <DialogHeader title={t('account.twoFactor.recoveryCodesTitle')} />
            <DialogBody>
              <RecoveryCodes codes={codes} />
            </DialogBody>
            <DialogFooter>
              <Button variant="primary" onClick={close}>
                {t('account.twoFactor.done')}
              </Button>
            </DialogFooter>
          </>
        ) : (
          <>
            <DialogHeader title={title ?? label} description={description} />
            <form.AppForm>
              <form.Form className="flex min-h-0 flex-col">
                <DialogBody className="flex flex-col gap-4">
                  <form.AppField name="password">
                    {(field) => (
                      <field.PasswordField
                        label={t('account.password.current')}
                        autoComplete="current-password"
                        disabled={isPending}
                      />
                    )}
                  </form.AppField>
                  <form.RootError />
                </DialogBody>
                <DialogFooter>
                  <DialogClose
                    disabled={isPending}
                    render={
                      <Button variant="secondary">
                        {t('account.password.cancel')}
                      </Button>
                    }
                  />
                  <Button
                    type="submit"
                    variant={danger ? 'danger' : 'primary'}
                    loading={isPending}
                  >
                    {label}
                  </Button>
                </DialogFooter>
              </form.Form>
            </form.AppForm>
          </>
        )}
      </Dialog>
    </>
  );
}

/**
 * The two-factor row of the profile page. The state reads as the row's
 * description, so the control column stays one line wide.
 */
export function TwoFactorSettings() {
  const t = useTranslations('settings');
  const format = useFormatter();
  const status = useQuery(userQueries.twoFactor());
  const data = status.data;

  // Nothing until the state is known: "Off" while loading would be a claim.
  const description = !data
    ? undefined
    : data.enabled
      ? t('account.twoFactor.since', {
          date: data.enabled_at
            ? format.dateTime(new Date(data.enabled_at), 'date')
            : '',
          count: data.recovery_codes_remaining,
        })
      : t('account.twoFactor.description');

  return (
    <SettingRow title={t('account.twoFactor.title')} description={description}>
      <QueryState
        query={status}
        placeholder={<Skeleton className="h-8 w-36" />}
        title={t('account.twoFactor.loadFailed')}
      >
        {({ enabled }) => (
          <div className="flex flex-wrap items-center gap-2">
            {enabled && (
              <>
                <PasswordActionDialog
                  action="regenerate"
                  label={t('account.twoFactor.regenerate')}
                  description={t('account.twoFactor.regenerateDescription')}
                />
                <PasswordActionDialog
                  action="disable"
                  danger
                  label={t('account.twoFactor.disable')}
                  title={t('account.twoFactor.disableTitle')}
                  description={t('account.twoFactor.disableDescription')}
                />
              </>
            )}
            <EnableDialog showTrigger={!enabled} />
          </div>
        )}
      </QueryState>
    </SettingRow>
  );
}

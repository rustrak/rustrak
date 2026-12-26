import { Button, Input, SettingRow, SettingSection } from '@rustrak/ui';
import { useMutation } from '@tanstack/react-query';
import { useState } from 'react';
import { toast } from 'sonner';
import { repositoryMutations } from '@/features/repository/api/mutations';
import {
  type Provider,
  providerName,
} from '@/features/repository/model/provider';
import { useTranslations } from '@/shared/i18n/use-translations';
import { useToastFailure } from '@/shared/ui/hooks/use-toast-failure';

/** The person's repository username, which is how assignees cross over. */
export function RepositoryLoginCard({
  login,
  provider,
}: {
  provider: Provider;
  login: string | null;
}) {
  const t = useTranslations('github');
  const toastFailure = useToastFailure();
  const [value, setValue] = useState(login ?? '');
  const [saved, setSaved] = useState(login ?? '');
  const { mutate, isPending } = useMutation({
    ...repositoryMutations(provider).setMyLogin(),
    onSuccess: (data) => {
      setValue(data.login ?? '');
      setSaved(data.login ?? '');
      toast.success(t('account.saved', { provider: providerName[provider] }));
    },
    onError: (error) =>
      toastFailure(
        t('account.saveFailed', { provider: providerName[provider] }),
        error,
      ),
  });

  const save = () => mutate(value.trim() || null);

  return (
    <SettingSection title={t('setup.you')}>
      <SettingRow
        title={t('account.title', { provider: providerName[provider] })}
        description={t('account.description', {
          provider: providerName[provider],
        })}
        htmlFor={provider + '-login'}
      >
        <form
          className="flex gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            save();
          }}
        >
          <Input
            id={provider + '-login'}
            value={value}
            onChange={(e) => setValue(e.target.value)}
            placeholder={provider === 'gitlab' ? 'username' : 'octocat'}
            disabled={isPending}
            leading={<span className="text-fg-subtle">@</span>}
            boxClassName="min-w-0 flex-1"
          />
          <Button
            type="submit"
            variant="secondary"
            loading={isPending}
            disabled={value.trim() === saved}
          >
            {t('save')}
          </Button>
        </form>
      </SettingRow>
    </SettingSection>
  );
}

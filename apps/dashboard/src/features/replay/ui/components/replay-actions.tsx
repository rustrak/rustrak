import { Button, confirm, DeleteIcon, Menu, MoreIcon } from '@rustrak/ui';
import { useMutation } from '@tanstack/react-query';
import { toast } from 'sonner';
import { replayMutations } from '@/features/replay/api/mutations';
import type { ApiError } from '@/shared/api/query';
import { useTranslations } from '@/shared/i18n/use-translations';
import { usePermissionsLater } from '@/shared/ui/hooks/use-permissions';
import { useRouter } from '@/shared/ui/hooks/use-router';
import { useToastFailure } from '@/shared/ui/hooks/use-toast-failure';

/** Delete, behind the menu, for whoever may delete replays. */
export function ReplayActions({
  projectId,
  replayId,
}: {
  projectId: number;
  replayId: string;
}) {
  const t = useTranslations('replays.actions');
  const toastFailure = useToastFailure();
  const router = useRouter();
  const del = useMutation(replayMutations.delete(projectId, replayId));
  const permissions = usePermissionsLater();
  if (!permissions.can('replays', 'delete', projectId)) return null;

  const remove = async () => {
    const ok = await confirm({
      title: t('deleteTitle'),
      description: t('deleteDescription'),
      tone: 'danger',
      confirmLabel: t('confirmDelete'),
      cancelLabel: t('cancel'),
    });
    if (!ok) return;
    // Leave once it is gone, so the list is read after the delete and
    // never shows it.
    await del.mutateAsync().then(
      () => {
        router.push(`/projects/${projectId}/replays`);
        toast.success(t('deleted'));
      },
      (error: ApiError) => toastFailure(t('deleteFailed'), error),
    );
  };

  return (
    <Menu
      align="end"
      trigger={
        <Button
          variant="ghost"
          icon={MoreIcon}
          aria-label={t('more')}
          disabled={del.isPending}
        />
      }
      actions={[
        {
          id: 'delete',
          label: t('delete'),
          icon: DeleteIcon,
          tone: 'danger',
          onSelect: remove,
        },
      ]}
    />
  );
}

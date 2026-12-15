import type { UptimeMonitorResponse } from '@rustrak/client';
import {
  Button,
  confirm,
  DeleteIcon,
  EditIcon,
  Menu,
  MoreIcon,
  MuteIcon,
  OkIcon,
} from '@rustrak/ui';
import { useMutation } from '@tanstack/react-query';
import { toast } from 'sonner';
import { uptimeMutations } from '@/features/uptime/api/mutations';
import { editUptimeHref, uptimeListHref } from '@/features/uptime/lib/href';
import type { ApiError } from '@/shared/api/query';
import { useTranslations } from '@/shared/i18n/use-translations';
import { Link } from '@/shared/ui/components/link';
import { usePermissionsLater } from '@/shared/ui/hooks/use-permissions';
import { useRouter } from '@/shared/ui/hooks/use-router';
import { useToastFailure } from '@/shared/ui/hooks/use-toast-failure';
import { NewUptimeAlert } from './new-uptime-alert';

/** Pause or resume the checks, edit, and delete behind the menu. */
export function UptimeActions({
  projectId,
  monitor,
  newAlertHref,
}: {
  projectId: number;
  /** A new alert about outages: the alerts' form, so the route's to say. */
  newAlertHref: string;
  monitor: UptimeMonitorResponse;
}) {
  const t = useTranslations('uptime');
  const toastFailure = useToastFailure();
  const router = useRouter();
  const update = useMutation(uptimeMutations.update(projectId));
  const del = useMutation(uptimeMutations.delete(projectId, monitor.id));
  const isPending = update.isPending || del.isPending;
  const permissions = usePermissionsLater();
  const canUpdate = permissions.can('uptime', 'update', projectId);
  const canDelete = permissions.can('uptime', 'delete', projectId);
  const disabled = monitor.status === 'disabled';

  const toggle = () =>
    update.mutate(
      { id: monitor.id, body: { status: disabled ? 'active' : 'disabled' } },
      {
        onError: (error) => toastFailure(t('actions.updateFailed'), error),
        onSuccess: () =>
          toast.success(t(disabled ? 'actions.enabled' : 'actions.disabled')),
      },
    );

  const remove = async () => {
    const ok = await confirm({
      title: t('actions.deleteTitle', { monitor: monitor.name }),
      description: t('actions.deleteDescription'),
      tone: 'danger',
      confirmLabel: t('actions.confirmDelete'),
      cancelLabel: t('actions.cancel'),
    });
    if (!ok) return;
    // Leave first: this page re-reading a deleted monitor can only 404.
    router.push(uptimeListHref(projectId));
    await del.mutateAsync().then(
      () => toast.success(t('actions.deleted')),
      (error: ApiError) => toastFailure(t('actions.deleteFailed'), error),
    );
  };

  return (
    <div className="flex items-center gap-2">
      <NewUptimeAlert projectId={projectId} href={newAlertHref} />
      {canUpdate ? (
        <>
          <Button
            icon={disabled ? OkIcon : MuteIcon}
            disabled={isPending}
            onClick={toggle}
          >
            {t(disabled ? 'actions.enable' : 'actions.disable')}
          </Button>
          <Button
            icon={EditIcon}
            render={<Link href={editUptimeHref(projectId, monitor.id)} />}
          >
            {t('actions.edit')}
          </Button>
        </>
      ) : null}
      {canDelete ? (
        <Menu
          align="end"
          trigger={
            <Button
              variant="ghost"
              icon={MoreIcon}
              aria-label={t('actions.more')}
              disabled={isPending}
            />
          }
          actions={[
            {
              id: 'delete',
              label: t('actions.delete'),
              icon: DeleteIcon,
              tone: 'danger',
              onSelect: remove,
            },
          ]}
        />
      ) : null}
    </div>
  );
}

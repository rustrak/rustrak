import type { LogResponse } from '@rustrak/client';
import { Button, CloseIcon, CopyIcon, SelectedIcon } from '@rustrak/ui';
import { useFormatter } from 'use-intl';
import { useRelativeTime } from '@/shared/i18n/use-now';
import { useTranslations } from '@/shared/i18n/use-translations';
import { AnsiText } from '@/shared/ui/components/ansi-text';
import { AttributeGroups } from '@/shared/ui/components/attribute-groups';
import { Fact, Narrow } from '@/shared/ui/components/fact';
import { useCopy } from '@/shared/ui/hooks/use-copy';

/**
 * One log line in full, opened in place under its row, as Sentry's log
 * table does: the message unwrapped, a line of facts -- the trace and the
 * environment narrow the list in one click -- and every attribute the SDK
 * sent, grouped by namespace in columns so a line with many stays short.
 * It grows open rather than appearing, so the eye follows it.
 */
export function LogDetail({
  log,
  onTrace,
  onEnvironment,
  onClose,
}: {
  log: LogResponse;
  /** Narrows the list to the logs of this line's trace. */
  onTrace: (traceId: string) => void;
  /** Narrows the list to the logs of this line's environment. */
  onEnvironment: (environment: string) => void;
  /** For a line opened above the list, which has no row to click shut. */
  onClose?: () => void;
}) {
  const t = useTranslations('logs');
  const format = useFormatter();
  const relativeTime = useRelativeTime();
  const { copied, copy } = useCopy();
  const at = new Date(log.timestamp);

  return (
    <div className="grid grid-rows-[1fr] opacity-100 transition-[grid-template-rows,opacity] duration-200 ease-out starting:grid-rows-[0fr] starting:opacity-0">
      <div className="min-h-0 overflow-hidden">
        <div className="flex flex-col gap-3 border-border-divider border-t bg-surface px-4 py-3">
          <div className="flex items-start gap-3">
            <pre className="max-h-40 min-w-0 flex-1 overflow-y-auto whitespace-pre-wrap break-words font-mono text-fg text-mono-sm">
              <AnsiText text={log.body ?? ''} fallback={t('emptyValue')} />
            </pre>
            <Button
              size="sm"
              variant="ghost"
              icon={copied ? SelectedIcon : CopyIcon}
              onClick={() => copy(JSON.stringify(log, null, 2))}
            >
              {t('copyJson')}
            </Button>
            {onClose ? (
              <Button
                size="sm"
                variant="ghost"
                icon={CloseIcon}
                aria-label={t('close')}
                onClick={onClose}
              />
            ) : null}
          </div>

          <dl className="grid grid-cols-[repeat(auto-fill,minmax(15rem,1fr))] gap-2">
            <Fact label={t('time')}>
              <span className="truncate" title={relativeTime(at)}>
                {format.dateTime(at, 'precise')}
              </span>
            </Fact>
            {log.environment ? (
              <Fact label={t('environment')}>
                <Narrow
                  label={t('sameEnvironment')}
                  onClick={() =>
                    log.environment && onEnvironment(log.environment)
                  }
                >
                  {log.environment}
                </Narrow>
              </Fact>
            ) : null}
            {log.trace_id ? (
              <Fact label={t('trace')}>
                <Narrow
                  label={t('sameTrace')}
                  onClick={() => log.trace_id && onTrace(log.trace_id)}
                >
                  {log.trace_id}
                </Narrow>
              </Fact>
            ) : null}
            {log.span_id ? (
              <Fact label={t('span')}>
                <span className="truncate">{log.span_id}</span>
              </Fact>
            ) : null}
          </dl>

          <AttributeGroups attributes={log.attributes} />
        </div>
      </div>
    </div>
  );
}

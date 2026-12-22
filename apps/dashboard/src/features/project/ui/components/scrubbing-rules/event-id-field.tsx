import { Input, OkIcon, Spinner } from '@rustrak/ui';
import { useQuery } from '@tanstack/react-query';
import { useState } from 'react';
import { projectQueries } from '@/features/project/api/queries';
import { eventIdOf } from '@/features/project/model/scrubbing-rules';
import { useTranslations } from '@/shared/i18n/use-translations';

type Status = 'invalid' | 'loading' | 'error' | 'loaded' | 'notFound' | null;

/**
 * The selectors one of the project's events offers, once its id is typed
 * and left, as Sentry's "Event ID (Optional)" field loads them.
 */
export function useEventSelectors(projectId: number) {
  const [text, setText] = useState('');
  const [eventId, setEventId] = useState<string>();
  const event = useQuery({
    ...projectQueries.selectorSuggestions(projectId, eventId ?? ''),
    enabled: eventId !== undefined,
  });
  const suggestions = event.data?.suggestions ?? [];

  const status = ((): Status => {
    if (!text.trim()) return null;
    if (eventIdOf(text) === undefined) return 'invalid';
    if (eventId === undefined) return null;
    if (event.isPending) return 'loading';
    if (event.isError) return 'error';
    return suggestions.length > 0 ? 'loaded' : 'notFound';
  })();

  return {
    text,
    setText,
    lookUp: () => setEventId(eventIdOf(text)),
    status,
    suggestions,
  };
}

const FAILED: Status[] = ['invalid', 'notFound', 'error'];

export function EventIdField({
  text,
  setText,
  lookUp,
  status,
}: Omit<ReturnType<typeof useEventSelectors>, 'suggestions'>) {
  const t = useTranslations('projects.scrubbingRules.form');
  const message = {
    invalid: t('eventInvalid'),
    notFound: t('eventNotFound'),
    error: t('eventFailed'),
  }[status as 'invalid' | 'notFound' | 'error'];

  return (
    <div className="grid gap-1.5 sm:col-span-2">
      <label
        htmlFor="scrubbing-event-id"
        className="font-medium text-fg text-sm"
      >
        {t('eventId')}
      </label>
      <div className="flex items-center gap-2">
        <Input
          id="scrubbing-event-id"
          className="font-mono"
          placeholder="7fab8c0b1a9f4d6b9e3a2c4d5e6f7a8b"
          value={text}
          invalid={status === 'invalid'}
          onChange={(e) => setText(e.target.value)}
          onBlur={lookUp}
          onKeyDown={(e) => {
            if (e.key === 'Enter' && !e.nativeEvent.isComposing) {
              e.preventDefault();
              lookUp();
            }
          }}
        />
        {status === 'loading' ? <Spinner size="sm" /> : null}
        {status === 'loaded' ? (
          <OkIcon
            aria-label={t('eventLoaded')}
            className="size-4 text-success-fg"
          />
        ) : null}
      </div>
      <p
        className={
          FAILED.includes(status)
            ? 'text-danger-fg text-meta'
            : 'text-fg-subtle text-hint'
        }
      >
        {message ?? t('eventHint')}
      </p>
    </div>
  );
}

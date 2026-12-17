import type { FeedbackResponse } from '@rustrak/client';
import { Text } from '@rustrak/ui';
import { useTranslations } from '@/shared/i18n/use-translations';
import { ReplayClip } from './replay-clip';

/** The session a feedback was sent from, opened just before it was sent. */
export function FeedbackReplay({ feedback }: { feedback: FeedbackResponse }) {
  const t = useTranslations('projectPages.feedback');
  return feedback.replay_id ? (
    <ReplayClip
      projectId={feedback.project_id}
      replayId={feedback.replay_id}
      errorAt={Date.parse(feedback.created_at)}
      frame={(clip) => (
        <section className="flex flex-col gap-2">
          <Text variant="meta" tone="subtle">
            {t('replay')}
          </Text>
          {clip}
        </section>
      )}
    />
  ) : null;
}

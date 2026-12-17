import type { AttachmentInfo, EventDetailResponse } from '@rustrak/client';
import { type UseQueryResult, useInfiniteQuery } from '@tanstack/react-query';
import {
  breadcrumbsMarkdown,
  stackTraceMarkdown,
} from '@/features/event/lib/event-markdown';
import type { readEventPayload } from '@/features/event/lib/event-payload';
import { readEvidence } from '@/features/event/lib/evidence';
import { readFeedback } from '@/features/event/lib/feedback';
import { formatStackTraceAsText } from '@/features/event/lib/format-stack-trace';
import { AttachmentsSection } from '@/features/event/ui/components/attachments-section';
import { Breadcrumbs } from '@/features/event/ui/components/breadcrumbs';
import { EventContext } from '@/features/event/ui/components/event-context';
import { EventDetails } from '@/features/event/ui/components/event-details';
import { EventHighlights } from '@/features/event/ui/components/event-highlights';
import { EventTags } from '@/features/event/ui/components/event-tags';
import { FeedbackSection } from '@/features/event/ui/components/feedback-section';
import { RawJson } from '@/features/event/ui/components/raw-json';
import type { FrameSourceUrl } from '@/features/event/ui/components/stack-frame-item';
import { StackTrace } from '@/features/event/ui/components/stack-trace';
import { ThreadsSection } from '@/features/event/ui/components/threads-section';
import { issueQueries } from '@/features/issue/api/queries';
import { UserFeedback } from '@/features/issue/ui/components/user-feedback';
import { replayIdOf } from '@/features/replay/lib/event-replay';
import { ReplayClip } from '@/features/replay/ui/components/replay-clip';
import type { ApiError } from '@/shared/api/query';
import { useTranslations } from '@/shared/i18n/use-translations';
import { CopyAsDropdown } from '@/shared/ui/components/copy-as-dropdown';
import { LoadFailure } from '@/shared/ui/components/load-failure';
import { usePermissionsLater } from '@/shared/ui/hooks/use-permissions';
import { Section } from './collapsible-section';

type EventPayload = ReturnType<typeof readEventPayload>;

/**
 * The stacked detail sections of an event, in reading order.
 *
 * Every one of them is conditional on the payload actually carrying that kind
 * of data, which is why it takes the whole parsed payload rather than a
 * flattened set of props: the `has` flags and the values they guard have to
 * come from the same parse or they can disagree.
 */
export function EventSections({
  projectId,
  issueId,
  attachments: attachmentsRead,
  event,
  payload,
  eventData,
  sourceUrl,
}: {
  projectId: number;
  issueId: string;
  /** Files sent with the event: inside a feedback, or a section of their own. */
  attachments: UseQueryResult<AttachmentInfo[], ApiError>;
  event: EventDetailResponse;
  payload: EventPayload;
  eventData: Record<string, unknown>;
  sourceUrl?: FrameSourceUrl;
}) {
  const t = useTranslations('projectPages');
  const { breadcrumbs, contexts, tags: safeTags, has } = payload;
  const feedback = readFeedback(eventData);
  const evidence = readEvidence(eventData);
  const attachmentHref = (attachment: AttachmentInfo) =>
    `/api/projects/${projectId}/attachments/${attachment.id}`;
  const attachments = attachmentsRead.data ?? [];
  // The replay the error was sent from, for a reader who may watch it.
  const replayId = usePermissionsLater().can('replays', 'read', projectId)
    ? replayIdOf(eventData)
    : undefined;
  // The feedback users sent about the issue, which the loader started.
  const userReportsRead = useInfiniteQuery(
    issueQueries.userReports(projectId, issueId),
  );
  const userReports = userReportsRead.data;

  return (
    <div className="overflow-hidden rounded-xl border border-border-subtle bg-surface max-md:-mx-page-gutter max-md:rounded-none max-md:border-x-0">
      {feedback && (
        <Section id="feedback" title={t('event.sectionFeedback')}>
          <FeedbackSection
            feedback={feedback}
            errorHref={
              feedback.associatedEventId
                ? `/projects/${projectId}/events/sentry/${feedback.associatedEventId}`
                : null
            }
            attachments={attachments}
            attachmentHref={attachmentHref}
          />
        </Section>
      )}

      <FailedRead
        id="user-feedback"
        section={t('event.sectionUserFeedback')}
        title={t('event.userFeedbackFailed')}
        read={userReportsRead}
      />

      {(userReports?.pages[0]?.items.length ?? 0) > 0 && (
        <Section id="user-feedback" title={t('event.sectionUserFeedback')}>
          <UserFeedback projectId={projectId} issueId={issueId} />
        </Section>
      )}

      {evidence.length > 0 && (
        <Section id="evidence" title={t('event.sectionEvidence')}>
          <dl className="flex flex-col gap-2">
            {evidence.map(([key, value]) => (
              <div key={key} className="flex items-start gap-4">
                <dt className="w-1/4 shrink-0 text-body text-fg-muted">
                  {t(`event.evidence.${key}`)}
                </dt>
                <dd className="min-w-0 flex-1 break-all font-mono text-fg-secondary text-mono-sm">
                  {value}
                </dd>
              </div>
            ))}
          </dl>
        </Section>
      )}

      <Section id="highlights" title={t('event.sectionHighlights')}>
        <EventHighlights
          event={event}
          tags={safeTags}
          contexts={contexts}
          eventData={eventData}
        />
      </Section>

      {has.stackTrace && (
        <StackTraceSection
          payload={payload}
          platform={event.platform}
          sourceUrl={sourceUrl}
        />
      )}

      {replayId && (
        <ReplayClip
          projectId={projectId}
          replayId={replayId}
          errorAt={Date.parse(event.timestamp)}
          frame={(clip) => (
            <Section id="replay" title={t('event.sectionReplay')}>
              {clip}
            </Section>
          )}
        />
      )}

      {has.breadcrumbs && (
        <Section
          id="breadcrumbs"
          title={t('event.sectionBreadcrumbs')}
          actions={
            <CopyAsDropdown
              formats={[
                {
                  label: t('event.formatMarkdown'),
                  value: breadcrumbsMarkdown(breadcrumbs),
                },
                {
                  label: t('event.formatJson'),
                  value: JSON.stringify(breadcrumbs, null, 2),
                },
              ]}
            />
          }
        >
          <Breadcrumbs breadcrumbs={breadcrumbs} />
        </Section>
      )}

      {has.tags && (
        <Section id="tags" title={t('event.sectionTags')}>
          <EventTags tags={safeTags} />
        </Section>
      )}

      {payload.contextGroups.length > 0 && (
        <Section id="context" title={t('event.sectionContext')}>
          <EventContext groups={payload.contextGroups} />
        </Section>
      )}

      <FailedRead
        id="attachments"
        section={t('event.sectionAttachments')}
        title={t('event.attachmentsFailed')}
        read={attachmentsRead}
      />

      {!feedback && attachments.length > 0 && (
        <Section id="attachments" title={t('event.sectionAttachments')}>
          <AttachmentsSection
            attachments={attachments}
            attachmentHref={attachmentHref}
          />
        </Section>
      )}

      <Section id="details" title={t('event.sectionDetails')}>
        <EventDetails event={event} />
      </Section>

      <Section id="raw" title={t('event.sectionRawJson')} defaultOpen={false}>
        <RawJson data={eventData} />
      </Section>
    </div>
  );
}

/** The stack trace: per thread when the event has threads, else flat. */
function StackTraceSection({
  payload: { exception, threads, has },
  platform,
  sourceUrl,
}: {
  payload: EventPayload;
  platform: EventDetailResponse['platform'];
  sourceUrl?: FrameSourceUrl;
}) {
  const t = useTranslations('projectPages');
  return (
    <Section
      id="stacktrace"
      title={t('event.sectionStackTrace')}
      actions={
        // ThreadsSection owns its own copy control: the active
        // thread/exception pairing is its state.
        has.threads ? undefined : (
          <CopyAsDropdown
            formats={[
              {
                label: t('event.formatMarkdown'),
                value: stackTraceMarkdown(exception),
              },
              {
                label: t('event.formatPlainText'),
                value: formatStackTraceAsText(exception, platform),
              },
              {
                label: t('event.formatJson'),
                value: JSON.stringify(exception, null, 2),
              },
            ]}
          />
        )
      }
    >
      {has.threads ? (
        <ThreadsSection
          threads={threads}
          exception={exception}
          platform={platform}
          sourceUrl={sourceUrl}
        />
      ) : (
        <StackTrace
          exception={exception}
          platform={platform}
          sourceUrl={sourceUrl}
        />
      )}
    </Section>
  );
}

/**
 * A read the event opens without, failed: shown in the section it would have
 * filled, with a retry, rather than as if there were nothing. Data wins over
 * a later failure, as in `QueryState`: a failed background refetch keeps what
 * was on screen.
 */
function FailedRead({
  id,
  section,
  title,
  read,
}: {
  id: string;
  section: string;
  title: string;
  read: {
    data: unknown;
    error: ApiError | null;
    refetch: () => Promise<unknown>;
  };
}) {
  if (read.data !== undefined || !read.error) return null;
  return (
    <Section id={id} title={section}>
      <LoadFailure
        error={read.error.error}
        title={title}
        notFoundOnMissing={false}
        onRetry={() => void read.refetch()}
      />
    </Section>
  );
}

import { Tooltip } from '@rustrak/ui';
import { useTranslations } from '@/shared/i18n/use-translations';
import {
  type Chunk,
  chunksOf,
  type MetaNode,
  remarkOf,
} from '@/shared/lib/meta';

/**
 * A value as the server stored it, with what data scrubbing changed in it
 * marked, as Sentry marks it: each redaction tinted, with a tooltip naming
 * how and where the rule was set; a value taken out reads `<redacted>`.
 * Without `meta`, the text alone.
 */
export function AnnotatedText({
  text,
  meta,
  clean = (t) => t,
}: {
  text: string | null | undefined;
  meta: MetaNode | undefined;
  /** Run on each piece once cut, such as taking out color codes, whose
   *  bytes the ranges count. */
  clean?: (text: string) => string;
}) {
  const first = meta?.rem?.[0];
  if (!first) return <>{text == null ? text : clean(text)}</>;
  if (text == null || text === '') {
    return <Redaction remark={{ rule: first[0], kind: first[1] }} empty />;
  }
  // Keyed by where each starts in the text, which no two share.
  let at = 0;
  return (
    <>
      {chunksOf(text, meta, clean).map((chunk) => {
        const start = at;
        at += chunk.text.length;
        return chunk.remark ? (
          <Redaction key={start} remark={chunk.remark} text={chunk.text} />
        ) : (
          chunk.text
        );
      })}
    </>
  );
}

function Redaction({
  remark,
  text,
  empty = false,
}: {
  remark: NonNullable<Chunk['remark']>;
  text?: string;
  empty?: boolean;
}) {
  const t = useTranslations('common');
  const { method, source } = remarkOf(remark);
  return (
    <Tooltip content={t(`scrubbed.${source}`, { method })}>
      <span className="cursor-default rounded-sm bg-danger-surface">
        {empty ? <i>{`<${t('scrubbed.redacted')}>`}</i> : text}
      </span>
    </Tooltip>
  );
}

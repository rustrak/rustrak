import { Fragment, type ReactNode } from 'react';
import { ansiCss, ansiSpans } from '@/shared/lib/ansi';

/**
 * A log message with the ANSI colours it carries applied, or the plain text
 * when it carries none.
 *
 * The ordinary case is a message with no escapes at all, and it is drawn as
 * bare text: no spans, nothing for a caller's layout to work around. Only a
 * coloured message pays for the extra nodes.
 *
 * **Nothing here is parsed as HTML.** A log body is written by whatever the
 * sender chose, and the only vocabulary that reaches the DOM is the style
 * objects this file builds. `dangerouslySetInnerHTML` would hand the emitter the
 * page.
 */
export function AnsiText({
  text,
  fallback,
}: {
  text: string;
  fallback?: ReactNode;
}) {
  const spans = ansiSpans(text);

  if (spans.length === 0) return <>{fallback}</>;

  if (spans.length === 1 && Object.keys(spans[0].style).length === 0) {
    return <>{spans[0].text}</>;
  }

  return (
    <>
      {spans.map((span, index) => {
        const style = ansiCss(span.style);
        // A run's identity is its position: two runs of the same text can
        // differ only in the style that sits between them.
        // react-doctor-disable-next-line react-doctor/no-array-index-as-key
        const key = `${index}:${span.text}`;
        return (
          <Fragment key={key}>
            {style ? <span style={style}>{span.text}</span> : span.text}
          </Fragment>
        );
      })}
    </>
  );
}

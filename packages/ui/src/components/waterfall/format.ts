/**
 * A span's duration, in the unit that reads: microseconds under a
 * millisecond, a decimal only while the number is small enough to need
 * one, seconds past a thousand. Its own module because the waterfall's
 * consumers format durations outside the trace too -- a detail panel, a
 * summary line -- and a component file may only export components.
 *
 * `locale` is the BCP 47 tag the number is written in: `1,27 s` in French.
 * English without one.
 */
export function formatSpanDuration(ms: number, locale?: string): string {
  if (ms < 1) return `${digits(locale, 0).format(ms * 1000)} µs`;
  if (ms < 1000) return `${digits(locale, ms < 10 ? 1 : 0).format(ms)} ms`;
  return `${digits(locale, 2).format(ms / 1000)} s`;
}

/** One formatter per locale and places: a trace formats hundreds of spans. */
const formatters = new Map<string, Intl.NumberFormat>();

function digits(locale: string | undefined, places: number): Intl.NumberFormat {
  const tag = locale ?? 'en-US';
  const key = `${tag}/${places}`;
  let formatter = formatters.get(key);
  if (!formatter) {
    formatter = new Intl.NumberFormat(tag, {
      minimumFractionDigits: places,
      maximumFractionDigits: places,
    });
    formatters.set(key, formatter);
  }
  return formatter;
}

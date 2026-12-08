import type { TransactionOverviewResponse } from '@rustrak/client';
import {
  cn,
  Figure,
  FigureStrip,
  SegmentedControl,
  SegmentedItem,
} from '@rustrak/ui';
import type { ReactNode } from 'react';
import { useFormatter } from 'use-intl';
import {
  FAILURE_TEXT,
  failureTone,
  perMinute,
} from '@/features/transaction/model/endpoints';
import {
  change,
  type FigureKind,
  type TransactionKind,
} from '@/features/transaction/model/overview';
import { useTranslations } from '@/shared/i18n/use-translations';
import { useDuration } from '@/shared/ui/hooks/use-duration';

const KINDS: TransactionKind[] = ['all', 'web', 'jobs'];

/** Every transaction, the web requests only, or the jobs only. */
export function KindSwitch({
  kind,
  onChange,
}: {
  kind: TransactionKind;
  onChange: (kind: TransactionKind) => void;
}) {
  const t = useTranslations('performance.overview');
  return (
    <SegmentedControl
      aria-label={t('kind')}
      value={kind}
      onValueChange={(value) => onChange(value as TransactionKind)}
    >
      {KINDS.map((k) => (
        <SegmentedItem key={k} value={k}>
          {t(`kinds.${k}`)}
        </SegmentedItem>
      ))}
    </SegmentedControl>
  );
}

/**
 * The project in four figures, each against the window just before: how
 * much it runs, how slow it is at the middle and at the tail, and how often
 * it fails. A change only takes a colour when it is worse by more than noise.
 */
export function OverviewFigures({
  overview,
  windowHours,
}: {
  overview: TransactionOverviewResponse;
  windowHours: number;
}) {
  const t = useTranslations('performance.overview');
  const format = useFormatter();
  const duration = useDuration();
  const { current, previous } = overview;
  const before = previous.count > 0 ? previous : null;
  const tone = failureTone(current.failure_rate);

  const footnote = (figure: FigureKind, now: number, then?: number) => {
    const moved = change(figure, now, then ?? null);
    if (!moved) return t('noPrevious');
    const value =
      figure === 'failures'
        ? t('points', {
            change: format.number(moved.delta * 100, {
              maximumFractionDigits: 1,
              signDisplay: 'exceptZero',
            }),
          })
        : format.number(moved.delta, {
            style: 'percent',
            maximumFractionDigits: 0,
            signDisplay: 'exceptZero',
          });
    return (
      <span className={cn(moved.worse && 'text-sev-warning-fg')}>
        {t('vsPrevious', { change: value })}
      </span>
    );
  };

  const rate = (count: number) => perMinute(count, windowHours);
  const figures: [string, ReactNode, ReactNode][] = [
    [
      t('callsPerMinute'),
      format.number(rate(current.count), { maximumFractionDigits: 2 }),
      footnote(
        'calls',
        rate(current.count),
        before ? rate(before.count) : undefined,
      ),
    ],
    [
      'p50',
      duration(current.p50_ms),
      footnote('latency', current.p50_ms, before?.p50_ms),
    ],
    [
      'p95',
      duration(current.p95_ms),
      footnote('latency', current.p95_ms, before?.p95_ms),
    ],
    [
      t('failures'),
      <span className={tone ? FAILURE_TEXT[tone] : undefined}>
        {format.number(current.failure_rate, {
          style: 'percent',
          maximumFractionDigits: 1,
        })}
      </span>,
      footnote('failures', current.failure_rate, before?.failure_rate),
    ],
  ];

  return (
    <FigureStrip className="grid-cols-2 xl:grid-cols-4">
      {figures.map(([label, value, note]) => (
        <Figure key={label} label={label} value={value} footnote={note} />
      ))}
    </FigureStrip>
  );
}

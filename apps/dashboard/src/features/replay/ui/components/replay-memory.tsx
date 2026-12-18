import { formatClock, TimeSeriesChart } from '@rustrak/ui';
import type { MemorySample } from '@/features/replay/lib/frames';
import { useTranslations } from '@/shared/i18n/use-translations';
import { formatBytes } from '@/shared/lib/utils';

/**
 * The page's used JS heap over the replay, as the SDK sampled it at each
 * flush. Only Chromium exposes it.
 */
export function ReplayMemory({
  samples,
  start,
}: {
  samples: MemorySample[];
  /** When the recording started, in ms. */
  start: number;
}) {
  const t = useTranslations('replays.memory');
  return (
    <TimeSeriesChart
      data={samples.map((s) => ({ at: s.at - start, used: s.used }))}
      series={[{ key: 'used', label: t('used'), color: 'var(--chart-1)' }]}
      xKey="at"
      height={160}
      formatX={(value) => formatClock(Math.max(0, Number(value)) / 1000)}
      formatY={formatBytes}
      label={t('used')}
    />
  );
}

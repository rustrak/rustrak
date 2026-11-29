import { useFormatter } from 'use-intl';

/** A share of a whole, 0 to 1, as a bar and its percentage. */
export function ShareBar({ share }: { share: number }) {
  const format = useFormatter();
  return (
    <span className="flex w-full items-center gap-2">
      <span className="h-1.5 min-w-0 flex-1 overflow-hidden rounded-pill bg-surface-chip">
        <span
          className="block h-full rounded-pill bg-chart-1"
          style={{ width: `${Math.max(share * 100, 1.5)}%` }}
        />
      </span>
      <span className="w-11 shrink-0 text-right text-fg-secondary text-meta tabular-nums">
        {format.number(share, {
          style: 'percent',
          maximumFractionDigits: share < 0.1 ? 1 : 0,
        })}
      </span>
    </span>
  );
}

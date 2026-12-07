import { Button, FilterIcon, Tooltip } from '@rustrak/ui';
import type { ReactNode } from 'react';

/** The box every fact sits in, all one size: a field. */
const CELL =
  'group flex h-8 min-w-0 items-center gap-1 rounded-md border border-border-subtle bg-panel pr-0.5 pl-2.5 font-mono text-fg text-mono-sm';

export function Fact({
  label,
  children,
}: {
  label: string;
  children: ReactNode;
}) {
  return (
    <div className="flex min-w-0 flex-col gap-1">
      <dt className="text-fg-subtle text-meta">{label}</dt>
      <dd className={CELL}>{children}</dd>
    </div>
  );
}

/** A value with the icon button that narrows the list to it. */
export function Narrow({
  label,
  onClick,
  children,
}: {
  label: string;
  onClick: () => void;
  children: ReactNode;
}) {
  return (
    <>
      <span className="min-w-0 flex-1 truncate">{children}</span>
      <Tooltip content={label}>
        <Button
          size="sm"
          variant="ghost"
          icon={FilterIcon}
          aria-label={label}
          onClick={onClick}
          className="opacity-0 focus-visible:opacity-100 group-hover:opacity-100"
        />
      </Tooltip>
    </>
  );
}

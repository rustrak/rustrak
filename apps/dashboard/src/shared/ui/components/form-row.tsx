import { Button, cn } from '@rustrak/ui';
import type { ReactNode } from 'react';

/**
 * One question of a page form: its label on the left, its answer on the
 * right. The alert editors are made of these, a rule's and a monitor's.
 */
export function FormRow({
  label,
  hint,
  children,
}: {
  label: string;
  hint?: ReactNode;
  children: ReactNode;
}) {
  return (
    <div className="grid gap-2 px-page-gutter py-5 md:grid-cols-[14rem_minmax(0,1fr)] md:gap-8">
      <div className="flex flex-col gap-0.5 pt-1">
        <span className="font-medium text-body text-fg">{label}</span>
        {hint ? <span className="text-fg-subtle text-hint">{hint}</span> : null}
      </div>
      <div className="flex min-w-0 flex-col gap-2">{children}</div>
    </div>
  );
}

/** One option of a choice, pressed or not. */
export function ChoiceChip({
  selected,
  mono,
  onClick,
  children,
}: {
  selected: boolean;
  mono?: boolean;
  onClick: () => void;
  children: ReactNode;
}) {
  return (
    <Button
      size="sm"
      variant={selected ? 'secondary' : 'ghost'}
      selected={selected}
      onClick={onClick}
      className={cn(mono && 'font-mono', !selected && 'border border-border')}
    >
      {children}
    </Button>
  );
}

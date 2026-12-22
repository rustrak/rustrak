import { Autocomplete } from '@base-ui/react/autocomplete';
import { cn } from '@rustrak/ui';
import {
  applyCompletion,
  completions,
} from '@/features/project/model/scrubbing-rules';

/** A selector to offer, and what it names or held. */
export interface SelectorOption {
  value: string;
  description?: string;
}

/**
 * A rule's selector, typed with its last word completed, as Sentry's source
 * field does: the selectors that hold what was typed, `!`, and `&&` or `||`
 * after a whole one. Picking one replaces the word being typed, not the field.
 */
export function SourceField({
  id,
  value,
  onChange,
  onBlur,
  options,
  placeholder,
  invalid,
  disabled,
  describedBy,
}: {
  id?: string;
  value: string;
  onChange: (value: string) => void;
  onBlur?: () => void;
  options: SelectorOption[];
  placeholder?: string;
  invalid?: boolean;
  disabled?: boolean;
  describedBy?: string;
}) {
  const described = new Map(options.map((o) => [o.value, o.description]));
  const items = completions(
    value,
    options.map((o) => o.value),
  );

  return (
    <Autocomplete.Root
      items={items}
      filteredItems={items}
      mode="none"
      openOnInputClick
      value={value}
      onValueChange={(next, details) =>
        onChange(
          details.reason === 'item-press' ? applyCompletion(value, next) : next,
        )
      }
      disabled={disabled}
    >
      <Autocomplete.Input
        id={id}
        placeholder={placeholder}
        onBlur={onBlur}
        aria-invalid={invalid || undefined}
        aria-describedby={describedBy}
        autoComplete="off"
        spellCheck={false}
        className="flex h-9 w-full rounded-md border border-border-field bg-transparent px-2.5 py-2 font-mono text-sm shadow-xs outline-none transition-[color,box-shadow] focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 disabled:cursor-not-allowed disabled:opacity-50 aria-invalid:border-danger aria-invalid:ring-3 aria-invalid:ring-danger/20 dark:bg-surface-hover/30"
      />
      <Autocomplete.Portal>
        <Autocomplete.Positioner className="isolate z-50" sideOffset={4}>
          <Autocomplete.Popup className="max-h-72 w-(--anchor-width) origin-(--transform-origin) overflow-y-auto rounded-md bg-surface-floating p-1 text-fg shadow-md ring-1 ring-fg/10 data-empty:hidden">
            <Autocomplete.List>
              {(item: string) => (
                <Autocomplete.Item
                  key={item}
                  value={item}
                  className={cn(
                    'flex w-full cursor-default items-baseline gap-3 rounded-sm px-2 py-1.5 text-sm outline-hidden select-none',
                    'data-highlighted:bg-surface-hover',
                  )}
                >
                  <span className="shrink-0 font-mono">{item}</span>
                  {described.get(item) ? (
                    <span className="min-w-0 truncate text-meta text-fg-subtle">
                      {described.get(item)}
                    </span>
                  ) : null}
                </Autocomplete.Item>
              )}
            </Autocomplete.List>
          </Autocomplete.Popup>
        </Autocomplete.Positioner>
      </Autocomplete.Portal>
    </Autocomplete.Root>
  );
}

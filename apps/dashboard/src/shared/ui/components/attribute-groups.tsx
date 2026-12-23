import {
  Button,
  ChevronRightIcon,
  CopyIcon,
  cn,
  FilterIcon,
  focusRingInset,
  SelectedIcon,
  Tooltip,
} from '@rustrak/ui';
import { useState } from 'react';
import { useTranslations } from '@/shared/i18n/use-translations';
import {
  type AttributeGroup,
  attributeGroups,
  attributeText,
} from '@/shared/lib/attributes';
import { type MetaTree, nodeOf } from '@/shared/lib/meta';
import { annotatedScalar } from '@/shared/ui/components/annotated-scalar';
import { AnnotatedText } from '@/shared/ui/components/annotated-text';
import { DataTree } from '@/shared/ui/components/data-tree';
import { useCopy } from '@/shared/ui/hooks/use-copy';

/**
 * Every attribute an item was sent with, grouped by namespace in columns so
 * an item with many stays short: a log line's, a metric sample's.
 */
export function AttributeGroups({
  attributes,
  onFilter,
}: {
  attributes: unknown;
  /** Narrows what is listed to items with this value, when the page can. */
  onFilter?: (key: string, value: string) => void;
}) {
  const t = useTranslations('common');
  const groups = attributeGroups(attributes);
  if (groups.length === 0) return null;

  return (
    <section className="flex flex-col gap-2">
      <h3 className="flex items-center gap-1.5 text-fg-subtle text-meta">
        {t('attributes')}
        <span className="text-fg-ghost tabular-nums">
          {groups.reduce((n, g) => n + g.attributes.length, 0)}
        </span>
      </h3>
      <AttributeCards groups={groups} onFilter={onFilter} />
    </section>
  );
}

/**
 * One card per group, in columns rather than a grid: a short group lets the
 * next one rise into its place, so no group leaves a hole beside it.
 */
export function AttributeCards({
  groups,
  onFilter,
}: {
  groups: AttributeGroup[];
  onFilter?: (key: string, value: string) => void;
}) {
  const t = useTranslations('common');
  return (
    <div className="columns-1 gap-2 md:columns-2 xl:columns-3">
      {groups.map((group) => (
        <section
          key={group.id ?? group.name}
          aria-label={group.name || t('ownAttributes')}
          className="mb-2 break-inside-avoid overflow-hidden rounded-lg border border-border-subtle bg-panel"
        >
          <h4 className="flex h-8 items-center justify-between border-border-subtle border-b bg-surface px-3 font-mono text-fg-secondary text-mono-sm">
            {group.name || t('ownAttributes')}
            <span className="text-fg-ghost tabular-nums">
              {group.attributes.length}
            </span>
          </h4>
          <dl className="divide-y divide-border-divider">
            {group.attributes.map((attribute) => (
              <Attribute
                key={attribute.key}
                name={attribute.key}
                group={group.name}
                value={attribute.value}
                meta={attribute.meta}
                onFilter={onFilter}
              />
            ))}
          </dl>
        </section>
      ))}
    </div>
  );
}

/** The text of a value: none for one scrubbing took out, to read `<redacted>`. */
function shownText(value: unknown, meta: ReturnType<typeof nodeOf>) {
  return value == null && meta ? null : attributeText(value);
}

/**
 * One row of a group's card: the key without the group's name, which the
 * card's head says, the value, and on hover a copy button and, where the
 * page can filter, one that narrows it to this value. Every row is one
 * line, so a card reads as a form; a value that does not fit it (a stack
 * trace, a payload) opens below the row, across the whole card, with its
 * line breaks and indentation kept.
 */
function Attribute({
  name,
  group,
  value,
  meta,
  onFilter,
}: {
  name: string;
  group: string;
  value: unknown;
  /** What data scrubbing changed in it and in what it holds. */
  meta?: MetaTree;
  onFilter?: (key: string, value: string) => void;
}) {
  const t = useTranslations('common');
  const { copied, copy } = useCopy();
  const text = attributeText(value);
  const own = nodeOf(meta);
  const shown = <AnnotatedText text={shownText(value, own)} meta={own} />;
  // An object or array opens as a tree, so it always folds.
  const nested = value !== null && typeof value === 'object';
  // Folded onto one line, a value with line breaks loses them even if it fits.
  const multiline = text.includes('\n');
  // Only overflow is measured; the rest follows the value the row has now.
  const [long, setLong] = useState(false);
  const [open, setOpen] = useState(false);
  const hover =
    'relative opacity-0 focus-visible:opacity-100 group-hover:opacity-100';
  return (
    <div className="group relative grid grid-cols-[minmax(0,2fr)_minmax(0,3fr)] gap-x-3 font-mono text-mono-sm">
      <dt className="flex h-8 min-w-0 items-center pl-3 text-fg-subtle group-hover:bg-surface-hover">
        <span className="truncate" title={name}>
          {group && name.startsWith(`${group}.`)
            ? name.slice(group.length + 1)
            : name}
        </span>
      </dt>
      {/* `contents`, so the opened value can span both columns. */}
      <dd className="contents">
        <div className="-ml-3 flex h-8 min-w-0 items-center gap-1 pr-0.5 pl-3 text-fg group-hover:bg-surface-hover">
          {/* An open row keeps its button, even once its value no longer needs it. */}
          {long || nested || multiline || open ? (
            <button
              type="button"
              aria-expanded={open}
              onClick={() => setOpen(!open)}
              // Its hit area is the row's whole line, the key included.
              className={cn(
                'flex min-w-0 flex-1 cursor-pointer items-center gap-1 text-left after:absolute after:inset-x-0 after:top-0 after:h-8',
                focusRingInset,
              )}
            >
              <span className="min-w-0 flex-1 truncate">{shown}</span>
              <ChevronRightIcon
                size="sm"
                className={cn(
                  'shrink-0 text-fg-ghost transition-transform duration-200',
                  open && 'rotate-90',
                )}
              />
            </button>
          ) : (
            <span
              // Measured again when its width changes: a narrower window
              // can cut a value that fitted when the line opened.
              ref={(span) => {
                if (!span) return;
                const observer = new ResizeObserver(() => {
                  if (span.scrollWidth > span.clientWidth) setLong(true);
                });
                observer.observe(span);
                return () => observer.disconnect();
              }}
              className="min-w-0 flex-1 truncate"
            >
              {shown}
            </span>
          )}
          {onFilter ? (
            <Tooltip content={t('filterByValue')}>
              <Button
                size="sm"
                variant="ghost"
                icon={FilterIcon}
                aria-label={t('filterByValue')}
                onClick={() => onFilter(name, text)}
                className={hover}
              />
            </Tooltip>
          ) : null}
          <Button
            size="sm"
            variant="ghost"
            icon={copied ? SelectedIcon : CopyIcon}
            aria-label={t('copyLabel', { label: name })}
            onClick={() => copy(nested ? JSON.stringify(value, null, 2) : text)}
            className={hover}
          />
        </div>
        {open && nested ? (
          <DataTree
            value={value}
            scalar={annotatedScalar(meta)}
            className="col-span-2 max-h-96 overflow-auto border-border-divider border-t bg-surface py-2 pr-3 pl-7"
          />
        ) : open ? (
          <pre className="col-span-2 max-h-60 overflow-auto whitespace-pre-wrap break-words border-border-divider border-t bg-surface px-3 py-2 text-fg">
            {shown}
          </pre>
        ) : null}
      </dd>
    </div>
  );
}

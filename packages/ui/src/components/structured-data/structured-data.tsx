import { type KeyboardEvent, type ReactNode, useState } from 'react';
import { focusRingInset } from '../../lib/focus';
import { chevronExpand } from '../../lib/motion';
import { tv } from '../../lib/tv';
import { Count } from '../count/count';
import { ChevronRightIcon, CopyIcon, SelectedIcon } from '../icon/icon-catalog';

/**
 * A JSON value an SDK sent, as a tree: `user.data`, a context, a breadcrumb's
 * `data`, a whole event. One key per line, objects and arrays fold, and the
 * value's type is told by its colour.
 *
 * The first level is always shown. Below it, a container opens on its own
 * while it is less than two levels deep and holds five children or fewer.
 * Anything larger starts closed and shows its size, so a list of 93
 * permissions is one line until someone asks for it.
 *
 * It is a tree in the ARIA sense: one tab stop, then the arrow keys. A whole
 * line opens its node; with Alt, everything under it.
 */
const structured = tv({
  slots: {
    root: 'pl-4 font-mono text-mono-sm text-fg-secondary break-words',
    children: 'ml-1 border-l border-border-subtle pl-4',
    line: [
      'group group/line relative -mx-1 flex items-start gap-2 rounded-sm px-1',
      'hover:bg-surface-hover',
      focusRingInset,
    ],
    text: 'min-w-0 flex-1 whitespace-pre-wrap',
    key: 'text-fg-muted',
    punct: 'text-fg-ghost',
    // In the gutter left of the key, so folding keys line up with the rest.
    chevron: [
      'absolute inset-y-0 -left-3.5 my-auto text-fg-ghost',
      chevronExpand,
    ],
    actions: [
      'flex shrink-0 gap-1 opacity-0',
      'group-hover/line:opacity-100 group-focus-visible/line:opacity-100',
    ],
    action: 'rounded-sm text-fg-ghost hover:text-fg',
  },
});

const scalar = tv({
  variants: {
    kind: {
      string: 'text-fg',
      number: 'text-fg-brand',
      null: 'text-fg-ghost',
    },
  },
});

/** How many children a container may have and still open on its own. */
const AUTO_OPEN_LIMIT = 5;
/** How deep containers open on their own; the first level is depth 1. */
const AUTO_OPEN_DEPTH = 2;

type Labels = { copyValue: string; copyPath: string };

export interface StructuredDataProps {
  value: unknown;
  className?: string;
  /** Names the tree for assistive technology. */
  'aria-label'?: string;
  /** The row buttons' names, in the reader's language. */
  labels?: Labels;
  /**
   * Writes text to the clipboard. The default is the Clipboard API, which a
   * page served over plain HTTP does not have: pass the page's own helper.
   */
  copy?: (text: string) => unknown;
  /**
   * Draws a value that is not a container, given its keys from the root;
   * `undefined` leaves it to the tree. The event page marks with it what
   * data scrubbing changed.
   */
  scalar?: (value: unknown, keys: (string | number)[]) => ReactNode;
}

type Entry = {
  name: string;
  path: string;
  value: unknown;
  keys: (string | number)[];
};

function isContainer(value: unknown): value is object {
  return value !== null && typeof value === 'object';
}

/** A container's children, each with its path from the root. */
function entriesOf(
  value: object,
  path: string,
  keys: (string | number)[] = [],
): Entry[] {
  if (Array.isArray(value)) {
    return value.map((item, i) => ({
      name: String(i),
      path: `${path}[${i}]`,
      value: item,
      keys: [...keys, i],
    }));
  }
  return Object.entries(value).map(([name, item]) => ({
    name,
    keys: [...keys, name],
    // A key that is not an identifier is quoted at every level, so `a.b`
    // the key and `a.b` the path never meet.
    path: !/^[A-Za-z_$][\w$]*$/.test(name)
      ? `${path}[${JSON.stringify(name)}]`
      : path
        ? `${path}.${name}`
        : name,
    value: item,
  }));
}

/** Every container path strictly under `value`. */
function innerPaths(value: unknown, path: string): string[] {
  if (!isContainer(value)) return [];
  return entriesOf(value, path).flatMap((e) =>
    isContainer(e.value) ? [e.path, ...innerPaths(e.value, e.path)] : [],
  );
}

/** The paths of the rows on screen, in order. */
function visiblePaths(entries: Entry[], open: Set<string>): string[] {
  return entries.flatMap((e) => [
    e.path,
    ...(open.has(e.path) && isContainer(e.value)
      ? visiblePaths(entriesOf(e.value, e.path), open)
      : []),
  ]);
}

/** The paths that start open: small containers near the top. */
function defaultOpen(value: unknown, path = '', depth = 0): string[] {
  if (!isContainer(value)) return [];
  const entries = entriesOf(value, path);
  if (depth > 0) {
    if (depth >= AUTO_OPEN_DEPTH || entries.length > AUTO_OPEN_LIMIT) return [];
  }
  return [
    ...(depth > 0 ? [path] : []),
    ...entries.flatMap((e) => defaultOpen(e.value, e.path, depth + 1)),
  ];
}

export function StructuredData({
  value,
  className,
  'aria-label': ariaLabel,
  labels = { copyValue: 'Copy value', copyPath: 'Copy path' },
  copy = (text) => navigator.clipboard.writeText(text),
  scalar,
}: StructuredDataProps) {
  const [open, setOpen] = useState(() => new Set(defaultOpen(value)));
  // The row that holds the tree's one tab stop: the last one focused.
  const [active, setActive] = useState<string | null>(null);
  const { root } = structured();

  if (!isContainer(value)) {
    return (
      <div className={root({ className: ['pl-0', className] })}>
        {scalar?.(value, []) ?? <Scalar value={value} />}
      </div>
    );
  }

  const entries = entriesOf(value, '');
  if (entries.length === 0) {
    return (
      <div className={root({ className: ['pl-0', className] })}>
        <Preview value={value} size={0} isOpen={false} />
      </div>
    );
  }
  // The tab stop stays on a row that is on screen: a closed parent or a new
  // value can take the last focused one away.
  const tabStop =
    active && visiblePaths(entries, open).includes(active)
      ? active
      : entries[0]?.path;
  // Closing a node closes everything in it. Opening one opens only it, or,
  // with Alt, everything in it too.
  const toggle = (entry: Entry, all: boolean) => {
    const next = new Set(open);
    const inner = innerPaths(entry.value, entry.path);
    if (open.has(entry.path)) {
      for (const path of [entry.path, ...inner]) next.delete(path);
    } else {
      for (const path of [entry.path, ...(all ? inner : [])]) next.add(path);
    }
    setOpen(next);
  };

  return (
    <div
      role="tree"
      aria-label={ariaLabel}
      className={root({ className })}
      onKeyDown={onTreeKeyDown}
    >
      <Rows
        entries={entries}
        level={1}
        open={open}
        toggle={toggle}
        active={tabStop ?? null}
        setActive={setActive}
        labels={labels}
        copy={copy}
        scalar={scalar}
      />
    </div>
  );
}

/**
 * The keys of an ARIA tree, over the rows on screen: down and up move, Home
 * and End jump, right opens a closed row or enters an open one, left closes
 * an open row or climbs to its parent, Enter and Space toggle. Alt carries
 * through to the toggle, so Alt+Right opens everything under a row. C copies
 * the row's value and P its path, the buttons a mouse reaches on hover.
 */
function onTreeKeyDown(event: KeyboardEvent<HTMLDivElement>) {
  const rows = [
    ...event.currentTarget.querySelectorAll<HTMLElement>('[role=treeitem]'),
  ];
  const current = event.target as HTMLElement;
  const at = rows.indexOf(current);
  if (at < 0) return;
  const expanded = current.getAttribute('aria-expanded');
  const copies = { c: 'value', p: 'path' }[event.key];
  if (copies && !event.metaKey && !event.ctrlKey && !event.altKey) {
    event.preventDefault();
    current
      .querySelector<HTMLElement>(`:scope > * > [data-copy="${copies}"]`)
      ?.click();
    return;
  }
  const target = {
    ArrowDown: rows[at + 1],
    ArrowUp: rows[at - 1],
    Home: rows[0],
    End: rows[rows.length - 1],
    ArrowRight: expanded === 'true' ? rows[at + 1] : undefined,
    ArrowLeft: expanded === 'true' ? undefined : parentRow(rows, at),
  }[event.key];
  const toggles =
    (event.key === 'ArrowRight' && expanded === 'false') ||
    (event.key === 'ArrowLeft' && expanded === 'true') ||
    ((event.key === 'Enter' || event.key === ' ') && expanded !== null);
  if (target) {
    event.preventDefault();
    target.focus();
  } else if (toggles) {
    event.preventDefault();
    current.dispatchEvent(
      new MouseEvent('click', { bubbles: true, altKey: event.altKey }),
    );
  }
}

/** The closest row above `at` one level up. */
function parentRow(rows: HTMLElement[], at: number) {
  const level = Number(rows[at]?.getAttribute('aria-level'));
  for (let i = at - 1; i >= 0; i--) {
    if (Number(rows[i]?.getAttribute('aria-level')) < level) return rows[i];
  }
  return undefined;
}

StructuredData.displayName = 'StructuredData';

interface RowsProps {
  entries: Entry[];
  level: number;
  open: Set<string>;
  toggle: (entry: Entry, all: boolean) => void;
  active: string | null;
  setActive: (path: string) => void;
  labels: Labels;
  copy: (text: string) => unknown;
  scalar?: StructuredDataProps['scalar'];
  /** An array's items are listed without their index. */
  inArray?: boolean;
}

function Rows({ entries, ...props }: RowsProps) {
  return entries.map((entry) => (
    <Row key={entry.path} entry={entry} {...props} />
  ));
}

function Row({
  entry,
  ...props
}: Omit<RowsProps, 'entries'> & { entry: Entry }) {
  const { level, open, toggle, active, setActive, labels, inArray, copy } =
    props;
  const own = isContainer(entry.value)
    ? undefined
    : props.scalar?.(entry.value, entry.keys);
  const { children, line, text, key, punct, chevron, actions } = structured();
  const entries = isContainer(entry.value)
    ? entriesOf(entry.value, entry.path, entry.keys)
    : [];
  const folds = entries.length > 0;
  const isOpen = folds && open.has(entry.path);
  const isArray = Array.isArray(entry.value);

  return (
    <>
      <div
        role="treeitem"
        aria-level={level}
        aria-expanded={folds ? isOpen : undefined}
        aria-selected={false}
        tabIndex={entry.path === active ? 0 : -1}
        onFocus={(event) => {
          if (event.target === event.currentTarget) setActive(entry.path);
        }}
        onClick={folds ? (event) => toggle(entry, event.altKey) : undefined}
        className={line({ className: folds ? 'cursor-pointer' : undefined })}
      >
        {folds && <ChevronRightIcon size="xs" className={chevron()} />}
        <span className={text()}>
          {!inArray && (
            <>
              <span className={key()}>{entry.name}</span>
              <span className={punct()}>: </span>
            </>
          )}
          {own ?? (
            <Preview
              value={entry.value}
              size={entries.length}
              isOpen={isOpen}
            />
          )}
        </span>
        <span className={actions()}>
          <CopyButton
            kind="path"
            label={labels.copyPath}
            text={entry.path}
            copy={copy}
          />
          <CopyButton
            kind="value"
            label={labels.copyValue}
            text={copyText(entry.value)}
            copy={copy}
          />
        </span>
      </div>
      {isOpen && (
        <>
          <div role="none" className={children()}>
            <Rows
              {...props}
              entries={entries}
              level={level + 1}
              inArray={isArray}
            />
          </div>
          <div className={punct()}>{isArray ? ']' : '}'}</div>
        </>
      )}
    </>
  );
}

/** What follows a key: the value, or a container's brackets and size. */
function Preview({
  value,
  size,
  isOpen,
}: {
  value: unknown;
  size: number;
  isOpen: boolean;
}) {
  const { punct } = structured();
  if (!isContainer(value)) return <Scalar value={value} />;
  const [start, end] = Array.isArray(value) ? ['[', ']'] : ['{', '}'];
  if (size === 0 || isOpen) {
    return (
      <span className={punct()}>
        {start}
        {size === 0 && end}
      </span>
    );
  }
  return (
    <>
      <span className={punct()}>
        {start}…{end}{' '}
      </span>
      <Count tone="muted">{size}</Count>
    </>
  );
}

/** A string as it is; anything else as JSON, indented when it is nested. */
function copyText(value: unknown) {
  if (typeof value === 'string') return value;
  return JSON.stringify(value, null, isContainer(value) ? 2 : undefined);
}

function CopyButton({
  kind,
  label,
  text,
  copy,
}: {
  kind: 'value' | 'path';
  label: string;
  text: string;
  copy: (text: string) => unknown;
}) {
  const { action } = structured();
  const [copied, setCopied] = useState(false);
  // The check only shows once the text is on the clipboard.
  const write = async () => {
    try {
      await copy(text);
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    } catch {
      setCopied(false);
    }
  };
  return (
    <button
      type="button"
      tabIndex={-1}
      data-copy={kind}
      aria-label={label}
      title={label}
      className={action()}
      onClick={(event) => {
        // Copying is not opening the row it sits on.
        event.stopPropagation();
        void write();
      }}
    >
      {copied ? <SelectedIcon size="xs" /> : <CopyIcon size="xs" />}
    </button>
  );
}

function Scalar({ value }: { value: unknown }) {
  if (value === null || value === undefined) {
    return <span className={scalar({ kind: 'null' })}>null</span>;
  }
  if (typeof value === 'string') {
    return (
      <span className={scalar({ kind: 'string' })}>
        {JSON.stringify(value)}
      </span>
    );
  }
  if (typeof value === 'number' || typeof value === 'boolean') {
    return <span className={scalar({ kind: 'number' })}>{String(value)}</span>;
  }
  return <span>{String(value)}</span>;
}

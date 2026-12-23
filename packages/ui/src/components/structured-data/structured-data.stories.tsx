import type { Meta, StoryObj } from '@storybook/react-vite';
import { useState } from 'react';
import {
  expect,
  fireEvent,
  fn,
  spyOn,
  userEvent,
  within,
} from 'storybook/test';
import { StructuredData } from './structured-data';

/** A tenant a user belongs to, the kind of custom data an SDK sends. */
const TENANT = {
  tenantId: 'test-tenant',
  tenantName: 'Example Ltd',
  active: true,
  seats: 12,
  manager: null,
  featureIds: [],
  permissions: Array.from({ length: 93 }, (_, i) => `perm.${i}`),
  region: { name: 'eu-west', zones: ['a', 'b'] },
};

const meta = {
  title: 'Components/StructuredData',
  component: StructuredData,
  args: { value: TENANT, 'aria-label': 'Tenant' },
  parameters: { layout: 'padded' },
} satisfies Meta<typeof StructuredData>;

export default meta;
type Story = StoryObj<typeof meta>;

/** The row of a key, to act on it as a reader would. */
function row(canvasElement: HTMLElement, key: string) {
  const item = within(canvasElement).getByText(key).closest('[role=treeitem]');
  if (!(item instanceof HTMLElement)) throw new Error(`no row for ${key}`);
  return item;
}

/** Every kind of value in one frame: strings, numbers, booleans, null, empty
    containers, a small object opened and a large array closed. */
export const States: Story = {
  play: async ({ canvasElement }) => {
    const canvas = within(canvasElement);

    await expect(canvas.getByText('"test-tenant"')).toBeInTheDocument();
    await expect(canvas.getByText('12')).toBeInTheDocument();
    await expect(canvas.getByText('true')).toBeInTheDocument();
    await expect(canvas.getByText('null')).toBeInTheDocument();
    // A small object at the first level opens by default.
    await expect(canvas.getByText('"eu-west"')).toBeInTheDocument();
    // 93 items is over the limit: closed, with its size showing.
    await expect(canvas.queryByText('"perm.0"')).not.toBeInTheDocument();
    await expect(canvas.getByText('93')).toBeInTheDocument();
    await expect(row(canvasElement, 'permissions')).toHaveAttribute(
      'aria-expanded',
      'false',
    );
  },
};

/** The whole line opens a node: the key, the brackets, the count. */
export const ClickTheLine: Story = {
  play: async ({ canvasElement }) => {
    const canvas = within(canvasElement);
    await userEvent.click(canvas.getByText('93'));
    await expect(canvas.getByText('"perm.92"')).toBeInTheDocument();

    await userEvent.click(canvas.getByText('permissions'));
    await expect(canvas.queryByText('"perm.0"')).not.toBeInTheDocument();
  },
};

/** Alt-click opens everything under a node, and closes it all again. */
export const AltClickOpensTheSubtree: Story = {
  args: { value: { a: { b: { c: { d: 'deep' } } } } },
  play: async ({ canvasElement }) => {
    const canvas = within(canvasElement);
    // `a` opens on its own; `b`, at the second level, does not.
    await expect(canvas.queryByText('"deep"')).not.toBeInTheDocument();

    fireEvent.click(canvas.getByText('b'), { altKey: true });
    await expect(canvas.getByText('"deep"')).toBeInTheDocument();

    // Closing `a` closes everything in it, so it opens closed again.
    await userEvent.click(canvas.getByText('a'));
    await expect(canvas.queryByText('b')).not.toBeInTheDocument();
    await userEvent.click(canvas.getByText('a'));
    await expect(canvas.queryByText('"deep"')).not.toBeInTheDocument();
  },
};

/** One tab stop, then the arrows of a tree: down and up move, right opens
    or enters, left closes or climbs to the parent. */
export const Keyboard: Story = {
  play: async ({ canvasElement }) => {
    const canvas = within(canvasElement);
    await userEvent.tab();
    await expect(row(canvasElement, 'tenantId')).toHaveFocus();

    // `region` is open, so the last row is its last child.
    await userEvent.keyboard('{End}');
    await expect(row(canvasElement, 'zones')).toHaveFocus();
    await userEvent.keyboard('{ArrowUp}{ArrowUp}{ArrowUp}');
    const permissions = row(canvasElement, 'permissions');
    await expect(permissions).toHaveFocus();

    await userEvent.keyboard('{ArrowRight}');
    await expect(permissions).toHaveAttribute('aria-expanded', 'true');
    await userEvent.keyboard('{ArrowRight}');
    await expect(
      canvas.getByText('"perm.0"').closest('[role=treeitem]'),
    ).toHaveFocus();

    await userEvent.keyboard('{ArrowLeft}');
    await expect(permissions).toHaveFocus();
    await userEvent.keyboard('{ArrowLeft}');
    await expect(permissions).toHaveAttribute('aria-expanded', 'false');

    await userEvent.keyboard('{Enter}');
    await expect(permissions).toHaveAttribute('aria-expanded', 'true');
    await userEvent.keyboard('{Home}');
    await expect(row(canvasElement, 'tenantId')).toHaveFocus();
  },
};

/** A row's buttons copy its value, and its path from the root. */
export const Copy: Story = {
  play: async ({ canvasElement }) => {
    const write = spyOn(navigator.clipboard, 'writeText').mockResolvedValue();
    await userEvent.click(within(canvasElement).getByText('zones'));
    const zone = within(canvasElement)
      .getByText('"a"')
      .closest('[role=treeitem]');
    if (!(zone instanceof HTMLElement)) throw new Error('no row for zone a');

    await userEvent.click(
      within(zone).getByRole('button', { name: 'Copy path' }),
    );
    await expect(write).toHaveBeenLastCalledWith('region.zones[0]');
    await userEvent.click(
      within(zone).getByRole('button', { name: 'Copy value' }),
    );
    await expect(write).toHaveBeenLastCalledWith('a');

    await userEvent.click(
      within(row(canvasElement, 'region')).getByRole('button', {
        name: 'Copy value',
      }),
    );
    await expect(write).toHaveBeenLastCalledWith(
      JSON.stringify(TENANT.region, null, 2),
    );
    write.mockRestore();
  },
};

/** A scalar renders as itself, with no tree around it. */
export const Scalar: Story = {
  args: { value: 'just a string' },
  play: async ({ canvasElement }) => {
    const canvas = within(canvasElement);
    await expect(canvas.getByText('"just a string"')).toBeInTheDocument();
    await expect(canvas.queryByRole('tree')).not.toBeInTheDocument();
  },
};

/** An empty object or array at the root shows its brackets. */
export const EmptyRoot: Story = {
  args: { value: {} },
  play: async ({ canvasElement }) => {
    await expect(within(canvasElement).getByText('{}')).toBeInTheDocument();
  },
};

/** A root key with a dot is not the path to a nested one. */
export const UnambiguousPaths: Story = {
  args: { value: { 'a.b': { x: 1 }, a: { b: { y: 2 } } } },
  play: async ({ canvasElement }) => {
    const write = spyOn(navigator.clipboard, 'writeText').mockResolvedValue();
    const x = within(canvasElement).getByText('x').closest('[role=treeitem]');
    if (!(x instanceof HTMLElement)) throw new Error('no row for x');
    await userEvent.click(within(x).getByRole('button', { name: 'Copy path' }));
    await expect(write).toHaveBeenLastCalledWith('["a.b"].x');
    write.mockRestore();
  },
};

/** Closing the parent of the focused row leaves a way back in with Tab. */
export const ClosingKeepsATabStop: Story = {
  play: async ({ canvasElement }) => {
    await userEvent.click(row(canvasElement, 'name'));
    await expect(row(canvasElement, 'name')).toHaveFocus();
    await userEvent.click(row(canvasElement, 'region'));

    const stops = canvasElement.querySelectorAll(
      '[role=treeitem][tabindex="0"]',
    );
    await expect(stops).toHaveLength(1);
  },
};

/** The focused row copies from the keyboard: C its value, P its path. */
export const CopyFromTheKeyboard: Story = {
  play: async ({ canvasElement }) => {
    const write = spyOn(navigator.clipboard, 'writeText').mockResolvedValue();
    row(canvasElement, 'tenantId').focus();
    await userEvent.keyboard('c');
    await expect(write).toHaveBeenLastCalledWith('test-tenant');
    await userEvent.keyboard('p');
    await expect(write).toHaveBeenLastCalledWith('tenantId');
    write.mockRestore();
  },
};

/** The page can copy its own way, for a browser with no Clipboard API. */
export const CustomCopy: Story = {
  args: { copy: fn() },
  play: async ({ args, canvasElement }) => {
    await userEvent.click(
      within(row(canvasElement, 'seats')).getByRole('button', {
        name: 'Copy value',
      }),
    );
    await expect(args.copy).toHaveBeenCalledWith('12');
  },
};

/** A new value under a focused tree still leaves a way back in with Tab. */
export const NewValueKeepsATabStop: Story = {
  render: function Render() {
    const [value, setValue] = useState<Record<string, number>>({ a: 1 });
    return (
      <>
        <button type="button" onClick={() => setValue({ b: 2 })}>
          next
        </button>
        <StructuredData value={value} />
      </>
    );
  },
  play: async ({ canvasElement }) => {
    const canvas = within(canvasElement);
    await userEvent.click(canvas.getByText('a'));
    await userEvent.click(canvas.getByRole('button', { name: 'next' }));
    await expect(row(canvasElement, 'b')).toHaveAttribute('tabindex', '0');
  },
};

/** A page can draw a value its own way, given where it sits; the rest keep
    the tree's own. The event page marks what data scrubbing changed. */
export const CustomScalar: Story = {
  args: {
    value: { zones: ['a', 'b'], seats: 12 },
    scalar: (value, keys) =>
      keys.join('.') === 'zones.1' ? <mark>{String(value)}</mark> : undefined,
  },
  play: async ({ canvasElement }) => {
    const canvas = within(canvasElement);
    await expect(canvas.getByText('b').tagName).toBe('MARK');
    await expect(canvas.getByText('"a"')).toBeInTheDocument();
    await expect(canvas.getByText('12')).toBeInTheDocument();
  },
};

export const CustomRootScalar: Story = {
  args: {
    value: 'b',
    scalar: (value, keys) =>
      keys.length === 0 ? <mark>{String(value)}</mark> : undefined,
  },
  play: async ({ canvasElement }) => {
    const canvas = within(canvasElement);
    await expect(canvas.getByText('b').tagName).toBe('MARK');
  },
};

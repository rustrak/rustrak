import type { Meta, StoryObj } from '@storybook/react-vite';
import { useEffect, useState } from 'react';
import {
  expect,
  fireEvent,
  fn,
  userEvent,
  waitFor,
  within,
} from 'storybook/test';
import { Button } from '../button/button';
import {
  ClickIcon,
  ErrorIcon,
  LinkIcon,
  NetworkIcon,
} from '../icon/icon-catalog';
import { Tooltip } from '../tooltip/tooltip';
import { ReplayPlayer, type ReplayPlayerProps } from './replay-player';
import { pageAt, type ReplayMark, urlPath } from './timeline';

const PAGES = [
  { at: 0, url: 'https://shop.example.com/' },
  { at: 13_000, url: 'https://shop.example.com/cart' },
  { at: 41_000, url: 'https://shop.example.com/checkout' },
  { at: 66_000, url: 'https://shop.example.com/checkout?failed=1' },
];

/** A purchase that fails: the payment is refused and the user insists. */
const MARKS: ReplayMark[] = [
  {
    id: 'add',
    at: 9_000,
    icon: ClickIcon,
    label: 'Click',
    detail: 'button#add',
  },
  {
    id: 'discount',
    at: 53_000,
    icon: NetworkIcon,
    label: 'POST 422',
    detail: '/api/discount',
    tone: 'error',
  },
  {
    id: 'pay',
    at: 60_000,
    icon: ClickIcon,
    label: 'Click',
    detail: 'button#pay',
  },
  {
    id: 'dead',
    at: 60_200,
    icon: ClickIcon,
    label: 'Dead click',
    detail: 'button#pay',
    tone: 'warning',
  },
  {
    id: 'crash',
    at: 60_400,
    icon: ErrorIcon,
    label: 'PaymentError',
    detail: 'Provider unavailable',
    tone: 'error',
  },
];

/** Stands for what an engine draws: the page open at this moment. */
function Picture({ time }: { time: number }) {
  return (
    <div className="flex size-full items-center justify-center bg-surface font-mono text-fg-subtle text-mono">
      {urlPath(PAGES[pageAt(PAGES, time)]?.url ?? '')}
    </div>
  );
}

type HarnessProps = Partial<ReplayPlayerProps> & { startAt?: number };

/** The least an engine does: a clock that runs while it plays. */
function Harness({ startAt = 0, ...props }: HarnessProps) {
  const [playing, setPlaying] = useState(false);
  const [time, setTime] = useState(startAt);
  const [speed, setSpeed] = useState(1);
  const [skipInactive, setSkipInactive] = useState(true);
  const total = props.total ?? 88_000;

  useEffect(() => {
    if (!playing) return;
    const timer = setInterval(
      () => setTime((now) => Math.min(total, now + 100 * speed)),
      100,
    );
    return () => clearInterval(timer);
  }, [playing, speed, total]);

  return (
    <ReplayPlayer
      playing={playing}
      time={time}
      total={total}
      speed={speed}
      skipInactive={skipInactive}
      pages={PAGES}
      marks={MARKS}
      idle={[{ from: 14_000, to: 39_000 }]}
      className="h-120 w-full overflow-hidden rounded-xl border border-border-subtle"
      {...props}
      onToggle={() => setPlaying(!playing)}
      onSeek={(to) => {
        setTime(to);
        props.onSeek?.(to);
      }}
      onSpeedChange={setSpeed}
      onSkipInactiveChange={setSkipInactive}
    >
      <Picture time={time} />
    </ReplayPlayer>
  );
}

const meta = {
  title: 'Components/ReplayPlayer',
  component: ReplayPlayer,
  parameters: { layout: 'padded' },
} satisfies Meta<typeof ReplayPlayer>;

export default meta;
type Story = StoryObj;

/** Every part at once, some way into the session. */
export const Session: Story = {
  render: () => <Harness startAt={53_000} />,
  play: async ({ canvasElement }) => {
    const canvas = within(canvasElement);
    await expect(canvas.getByText('0:53 / 1:28')).toBeInTheDocument();
    await expect(
      canvas.getByText('https://shop.example.com/checkout'),
    ).toBeInTheDocument();

    await userEvent.click(canvas.getByRole('button', { name: 'Play' }));
    await waitFor(() =>
      expect(canvas.getByText('0:54 / 1:28')).toBeInTheDocument(),
    );
    await userEvent.click(canvas.getByRole('button', { name: 'Pause' }));
    await expect(
      canvas.getByRole('button', { name: 'Play' }),
    ).toBeInTheDocument();
  },
};

const onSelectMark = fn();

/** A mark takes the playhead to its moment, and says which one it was. */
export const PickAMark: Story = {
  render: () => <Harness onSelectMark={onSelectMark} />,
  play: async ({ canvasElement }) => {
    onSelectMark.mockClear();
    const canvas = within(canvasElement);
    await userEvent.click(
      await canvas.findByRole('button', { name: 'POST 422: /api/discount' }),
    );
    await expect(canvas.getByText('0:53 / 1:28')).toBeInTheDocument();
    await expect(onSelectMark).toHaveBeenCalledOnce();
    await expect(onSelectMark).toHaveBeenCalledWith(
      expect.objectContaining({ id: 'discount' }),
    );
  },
};

/** Marks on top of each other are one, which opens a list to pick from. */
export const PickFromACluster: Story = {
  render: () => <Harness onSelectMark={onSelectMark} />,
  play: async ({ canvasElement }) => {
    onSelectMark.mockClear();
    const canvas = within(canvasElement);
    await userEvent.click(
      await canvas.findByRole('button', { name: '3 events' }),
    );
    // Opening the list moves nothing: which one is still to be said.
    await expect(canvas.getByText('0:00 / 1:28')).toBeInTheDocument();

    const list = within(await within(document.body).findByRole('dialog'));
    await userEvent.click(list.getByRole('button', { name: /PaymentError/ }));
    await expect(canvas.getByText('1:00 / 1:28')).toBeInTheDocument();
    await expect(onSelectMark).toHaveBeenCalledOnce();
    await expect(onSelectMark).toHaveBeenCalledWith(
      expect.objectContaining({ id: 'crash' }),
    );
    await waitFor(() =>
      expect(
        within(document.body).queryByRole('dialog'),
      ).not.toBeInTheDocument(),
    );
  },
};

/** Pointing at a mark says what it is before it is picked. */
export const PointAtAMark: Story = {
  render: () => <Harness />,
  play: async ({ canvasElement }) => {
    const canvas = within(canvasElement);
    await expect(canvas.queryByText('/api/discount')).not.toBeInTheDocument();
    await userEvent.hover(
      await canvas.findByRole('button', { name: 'POST 422: /api/discount' }),
    );
    // In the card's own ink: the page's is unreadable on it in the light theme.
    const ink = getComputedStyle(
      canvas.getByText('/checkout').closest('.bg-surface-tooltip') as Element,
    ).color;
    for (const text of ['POST 422', '/api/discount', '/checkout']) {
      await expect(getComputedStyle(canvas.getByText(text)).color).toBe(ink);
    }
  },
};

/** A larger font in the browser widens the card, which stays on the timeline. */
export const LargerFont: Story = {
  render: () => (
    <div className="w-100">
      <Harness
        marks={[{ id: 'end', at: 88_000, icon: ClickIcon, detail: 'a#end' }]}
      />
    </div>
  ),
  play: async ({ canvasElement }) => {
    const canvas = within(canvasElement);
    const root = document.documentElement;
    root.style.fontSize = '20px';
    try {
      const mark = await canvas.findByRole('button', { name: 'a#end' });
      await userEvent.hover(mark);
      const card = canvas
        .getByText('a#end')
        .closest('.bg-surface-tooltip') as HTMLElement;
      const timeline = card.parentElement as HTMLElement;
      await expect(card.getBoundingClientRect().right).toBeLessThanOrEqual(
        timeline.getBoundingClientRect().right + 0.5,
      );
    } finally {
      root.style.fontSize = '';
    }
  },
};

/** An event with nothing to say is still named, by its moment. */
export const UnnamedMark: Story = {
  render: () => (
    <Harness
      marks={[{ id: 'log', at: 9_000, icon: ErrorIcon, label: '', detail: '' }]}
    />
  ),
  play: async ({ canvasElement }) => {
    await expect(
      await within(canvasElement).findByRole('button', { name: '0:09' }),
    ).toBeInTheDocument();
  },
};

/** Marks group by the room there is; the list open stays the one opened. */
export const ResizedWithAListOpen: Story = {
  render: () => (
    <div data-testid="room" style={{ width: 234 }}>
      <Harness
        total={1_000}
        pages={[]}
        marks={[0, 70, 400, 410, 800, 810].map((at) => ({
          id: String(at),
          at,
          icon: ClickIcon,
          detail: `a#${at}`,
        }))}
      />
    </div>
  ),
  play: async ({ canvasElement }) => {
    const canvas = within(canvasElement);
    const lane = within(await canvas.findByRole('group', { name: 'Events' }));
    await expect(lane.getAllByRole('button')).toHaveLength(4);
    await userEvent.click(lane.getAllByRole('button')[2] as HTMLElement);
    const body = within(document.body);
    await expect(
      await body.findByRole('button', { name: /a#400/ }),
    ).toBeInTheDocument();

    canvas.getByTestId('room').style.width = '134px';
    await waitFor(() =>
      expect(canvasElement.querySelectorAll('[data-mark]')).toHaveLength(3),
    );
    await waitFor(() =>
      expect(body.getByRole('button', { name: /a#400/ })).toBeVisible(),
    );
    await expect(
      body.queryByRole('button', { name: /a#800/ }),
    ).not.toBeInTheDocument();
  },
};

/** The address is a menu of every page, each at the moment it was opened. */
export const Pages: Story = {
  render: () => <Harness />,
  play: async ({ canvasElement }) => {
    const canvas = within(canvasElement);
    const address = canvas.getByRole('button', { name: 'Pages visited' });
    await expect(address).toHaveTextContent('1 / 4');
    await userEvent.click(address);
    // Sunk for as long as it holds the menu open, as every trigger.
    await waitFor(() => expect(getComputedStyle(address).scale).toBe('0.97'));
    await userEvent.click(
      await within(document.body).findByRole('menuitem', { name: /\/cart/ }),
    );
    await expect(canvas.getByText('0:13 / 1:28')).toBeInTheDocument();
    await expect(address).toHaveTextContent('2 / 4');
  },
};

/** The keys every player has, while the focus is in it. */
export const Keyboard: Story = {
  render: () => <Harness startAt={30_000} />,
  play: async ({ canvasElement }) => {
    const canvas = within(canvasElement);
    const position = canvas.getByRole('slider', { name: 'Position' });
    position.focus();

    await userEvent.keyboard('{ArrowRight}');
    await expect(position).toHaveAttribute('aria-valuetext', '0:40 / 1:28');
    await userEvent.keyboard('{ArrowLeft}{ArrowLeft}');
    await expect(position).toHaveAttribute('aria-valuetext', '0:20 / 1:28');
    // Never past the start.
    await userEvent.keyboard('{ArrowLeft}{ArrowLeft}{ArrowLeft}');
    await expect(position).toHaveAttribute('aria-valuetext', '0:00 / 1:28');

    await userEvent.keyboard(' ');
    await expect(
      canvas.getByRole('button', { name: 'Pause' }),
    ).toBeInTheDocument();
  },
};

/** The marks are one tab stop; the arrows walk them and Enter picks one. */
export const KeyboardMarks: Story = {
  render: () => <Harness />,
  play: async ({ canvasElement }) => {
    const canvas = within(canvasElement);
    const first = await canvas.findByRole('button', {
      name: 'Click: button#add',
    });
    canvas.getByRole('slider', { name: 'Position' }).focus();
    await userEvent.tab();
    await expect(first).toHaveFocus();

    await userEvent.keyboard('{ArrowRight}');
    const second = canvas.getByRole('button', {
      name: 'POST 422: /api/discount',
    });
    await expect(second).toHaveFocus();
    // Walking them leaves the playhead alone, and names the one reached.
    await expect(canvas.getByText('0:00 / 1:28')).toBeInTheDocument();
    await expect(canvas.getByText('/api/discount')).toBeInTheDocument();

    await userEvent.keyboard('{Enter}');
    await expect(canvas.getByText('0:53 / 1:28')).toBeInTheDocument();

    await userEvent.tab();
    await expect(canvas.getByRole('button', { name: 'Play' })).toHaveFocus();
  },
};

/**
 * On a page that is about the replay, the keys work wherever the focus is,
 * except where they are somebody else's: a search field types.
 */
export const ShortcutsOnThePage: Story = {
  render: () => (
    <>
      <input aria-label="Search" className="mb-4" />
      <Harness shortcuts />
    </>
  ),
  play: async ({ canvasElement }) => {
    const canvas = within(canvasElement);
    await userEvent.keyboard('{ArrowRight}');
    await expect(canvas.getByText('0:10 / 1:28')).toBeInTheDocument();

    await userEvent.click(canvas.getByRole('textbox', { name: 'Search' }));
    await userEvent.keyboard('a b{ArrowLeft}');
    await expect(canvas.getByRole('textbox')).toHaveValue('a b');
    await expect(canvas.getByText('0:10 / 1:28')).toBeInTheDocument();
    await expect(
      canvas.getByRole('button', { name: 'Play' }),
    ).toBeInTheDocument();
  },
};

/** Speed, and whether the quiet stretches are skipped. */
export const SpeedAndInactivity: Story = {
  render: () => <Harness />,
  play: async ({ canvasElement }) => {
    const canvas = within(canvasElement);
    const speed = canvas.getByRole('button', { name: 'Speed' });
    await expect(speed).toHaveTextContent('1×');
    await userEvent.click(speed);
    await userEvent.click(
      await within(document.body).findByRole('menuitem', { name: '4×' }),
    );
    await expect(speed).toHaveTextContent('4×');

    const skip = canvas.getByRole('switch', { name: 'Skip inactivity' });
    await expect(skip).toBeChecked();
    await userEvent.click(skip);
    await expect(skip).not.toBeChecked();
  },
};

const onSeekEnd = fn();

/** The slider steps, and a session ends between two steps: it gets there. */
export const ToTheVeryEnd: Story = {
  render: () => <Harness total={88_060} onSeek={onSeekEnd} />,
  play: async ({ canvasElement }) => {
    const slider = within(canvasElement).getByRole('slider', {
      name: 'Position',
    });
    await fireEvent.change(slider, { target: { value: '90000' } });
    await expect(onSeekEnd).toHaveBeenLastCalledWith(88_060);
  },
};

/** It fills the window, and gives it back with the button or Escape. */
export const FullScreen: Story = {
  render: () => <Harness className="h-120 w-80 max-w-lg" />,
  play: async ({ canvasElement }) => {
    const canvas = within(canvasElement);
    const player = canvasElement.querySelector<HTMLElement>(
      '[data-slot=replay-player]',
    );
    const height = player?.clientHeight;
    const enter = canvas.getByRole('button', { name: 'Full screen' });

    await userEvent.click(enter);
    const leave = await canvas.findByRole('button', {
      name: 'Exit full screen',
    });
    await expect(player?.getBoundingClientRect().top).toBe(0);
    await waitFor(() =>
      expect(player?.getBoundingClientRect().height).toBe(window.innerHeight),
    );
    await expect(player?.getBoundingClientRect().width).toBe(
      document.documentElement.clientWidth,
    );
    await userEvent.click(leave);
    await waitFor(() => expect(player?.clientHeight).toBe(height));

    await userEvent.click(canvas.getByRole('button', { name: 'Full screen' }));
    await userEvent.keyboard('{Escape}');
    await waitFor(() => expect(player?.clientHeight).toBe(height));
  },
};

/** Left before the browser got there, the browser is taken back out too. */
export const LeftWhileEntering: Story = {
  render: () => <Harness />,
  play: async ({ canvasElement }) => {
    const canvas = within(canvasElement);
    const page = document.documentElement;
    let enter = () => {};
    const exit = fn(async () => {});
    page.requestFullscreen = () =>
      new Promise((resolve) => {
        enter = () => {
          Object.defineProperty(document, 'fullscreenElement', {
            configurable: true,
            value: page,
          });
          resolve();
        };
      });
    document.exitFullscreen = exit;
    try {
      await userEvent.click(
        canvas.getByRole('button', { name: 'Full screen' }),
      );
      await userEvent.click(
        await canvas.findByRole('button', { name: 'Exit full screen' }),
      );
      await expect(exit).not.toHaveBeenCalled();
      enter();
      await waitFor(() => expect(exit).toHaveBeenCalledOnce());
    } finally {
      // Back to the prototype's own.
      Reflect.deleteProperty(page, 'requestFullscreen');
      Reflect.deleteProperty(document, 'exitFullscreen');
      Reflect.deleteProperty(document, 'fullscreenElement');
    }
  },
};

/**
 * A phone's session is a video: one screen, nothing quiet to skip, so neither
 * the menu nor the switch is there.
 */
export const OneScreen: Story = {
  render: () => (
    <Harness
      total={20_000}
      pages={[{ at: 0, url: 'CartActivity' }]}
      marks={[]}
      idle={[]}
      skipInactive={undefined}
    />
  ),
  play: async ({ canvasElement }) => {
    const canvas = within(canvasElement);
    await expect(canvas.getByText('CartActivity')).toBeInTheDocument();
    await expect(
      canvas.queryByRole('button', { name: 'Pages visited' }),
    ).not.toBeInTheDocument();
    await expect(canvas.queryByRole('switch')).not.toBeInTheDocument();
  },
};

/** At the narrowest phone, the controls still have room for each other. */
export const Narrow: Story = {
  render: () => (
    <div className="w-80">
      <Harness
        startAt={53_000}
        actions={
          <Tooltip content="Copy link">
            <Button
              size="sm"
              variant="ghost"
              icon={LinkIcon}
              aria-label="Copy link"
            />
          </Tooltip>
        }
      />
    </div>
  ),
  play: async ({ canvasElement }) => {
    const canvas = within(canvasElement);
    const boxes = [
      canvas.getByRole('button', { name: 'Play' }),
      canvas.getByText('0:53 / 1:28'),
      canvas.getByRole('button', { name: 'Speed' }),
      canvas.getByRole('switch', { name: 'Skip inactivity' }),
      canvas.getByRole('button', { name: 'Copy link' }),
      canvas.getByRole('button', { name: 'Full screen' }),
    ].map((control) => control.getBoundingClientRect());
    for (const [i, box] of boxes.slice(1).entries()) {
      await expect(box.left).toBeGreaterThanOrEqual(boxes[i]?.right ?? 0);
    }
    const player = canvasElement.querySelector('[data-slot=replay-player]');
    await expect(boxes.at(-1)?.right).toBeLessThan(
      player?.getBoundingClientRect().right ?? 0,
    );
  },
};

/** Past an hour, with a mark every few seconds, the timeline still reads. */
export const LongSession: Story = {
  render: () => (
    <Harness
      total={5_400_000}
      marks={Array.from({ length: 900 }, (_, i) => ({
        id: String(i),
        at: i * 6_000,
        icon: ClickIcon,
        label: 'Click',
        detail: `button#${i}`,
        tone: i % 90 === 0 ? ('error' as const) : undefined,
      }))}
    />
  ),
  play: async ({ canvasElement }) => {
    const canvas = within(canvasElement);
    await expect(canvas.getByText('0:00 / 1:30:00')).toBeInTheDocument();
    const lane = canvas.getByRole('group', { name: 'Events' });
    await waitFor(() =>
      expect(within(lane).getAllByRole('button').length).toBeGreaterThan(10),
    );
    // Never closer than a pointer can tell apart.
    const lefts = within(lane)
      .getAllByRole('button')
      .map((mark) => mark.getBoundingClientRect().left);
    const gaps = lefts.slice(1).map((left, i) => left - (lefts[i] ?? 0));
    await expect(Math.min(...gaps)).toBeGreaterThanOrEqual(11.9);
  },
};

/** The app's words take the place of the English ones, one by one. */
export const InTheReadersWords: Story = {
  render: () => (
    <Harness
      labels={{ play: 'Reproducir', events: (count) => `${count} eventos` }}
    />
  ),
  play: async ({ canvasElement }) => {
    const canvas = within(canvasElement);
    await expect(
      canvas.getByRole('button', { name: 'Reproducir' }),
    ).toBeInTheDocument();
    await expect(
      await canvas.findByRole('button', { name: '3 eventos' }),
    ).toBeInTheDocument();
    await expect(
      canvas.getByRole('button', { name: 'Full screen' }),
    ).toBeInTheDocument();
  },
};

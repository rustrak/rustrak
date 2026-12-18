import { readFileSync } from 'node:fs';
import type { Page } from '@playwright/test';
import recordedShop from './fixtures/recorded-shop.json' with { type: 'json' };
import {
  createMember,
  createProject,
  expect,
  sendError,
  sendFeedback,
  sendMobileReplay,
  sendReplay,
  sendTransaction,
  test,
} from './support';

// A page as rrweb records it: where and how wide, the whole document once,
// then a pointer moving two seconds later.
function recording(text: string) {
  const start = Date.now() - 60_000;
  return [
    {
      type: 4,
      timestamp: start,
      data: { href: 'https://shop.example.com/', width: 1024, height: 768 },
    },
    {
      type: 2,
      timestamp: start,
      data: {
        node: {
          type: 0,
          id: 1,
          childNodes: [
            {
              type: 2,
              id: 2,
              tagName: 'html',
              attributes: {},
              childNodes: [
                {
                  type: 2,
                  id: 3,
                  tagName: 'body',
                  attributes: {},
                  childNodes: [{ type: 3, id: 4, textContent: text }],
                },
              ],
            },
          ],
        },
        initialOffset: { left: 0, top: 0 },
      },
    },
    {
      type: 3,
      timestamp: start + 2_000,
      data: { source: 1, positions: [{ x: 10, y: 10, id: 4, timeOffset: 0 }] },
    },
  ];
}

test('a replay plays back the page the browser recorded', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  await sendReplay(request, project.dsn, recording('Checkout total 42'));

  await page.goto(`/projects/${project.id}/replays`);
  await page.getByRole('row').filter({ hasText: '0:02' }).click();

  // The recorded document, rebuilt inside the player's frame.
  await expect(
    page.frameLocator('iframe').getByText('Checkout total 42'),
  ).toBeVisible();
  await page.getByRole('button', { name: 'Play' }).click();
  await expect(page.getByText('0:02 / 0:02')).toBeVisible();
});

test('a recorded frame never sends the viewer to an address', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  const events = recording('Framed page');
  // A frame given an image address, which only images and canvases take.
  const body = (events[1].data as any).node.childNodes[0].childNodes[0];
  body.childNodes.push({
    type: 2,
    id: 5,
    tagName: 'iframe',
    attributes: { rr_dataURL: 'https://leak.example.com/frame' },
    childNodes: [],
  });
  await sendReplay(request, project.dsn, events);
  const asked: string[] = [];
  await page.route('https://leak.example.com/**', (route) => {
    asked.push(route.request().url());
    return route.fulfill({ body: 'Leaked' });
  });

  await page.goto(`/projects/${project.id}/replays`);
  await page.getByRole('row').filter({ hasText: '0:02' }).click();
  await expect(
    page.frameLocator('iframe').getByText('Framed page'),
  ).toBeVisible();
  await page.getByRole('button', { name: 'Play' }).click();
  await expect(page.getByText('0:02 / 0:02')).toBeVisible();
  expect(asked).toEqual([]);
});

test('an error sent during a replay opens it from the issue, with the error on its timeline', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  // Nothing changed on the page after its first two seconds, but the session
  // went on to the error, a minute in.
  const replayId = await sendReplay(
    request,
    project.dsn,
    recording('Basket page'),
    { timestamp: Date.now() / 1000 },
  );
  const { issueId } = await sendError(request, project.dsn, {
    type: 'BasketError',
    value: 'total is NaN',
    replayId,
  });

  await page.goto(`/projects/${project.id}/issues/${issueId}`);
  // The clip beside the event plays the page the user was on, from just
  // before the error.
  await expect(
    page.frameLocator('iframe').getByText('Basket page'),
  ).toBeVisible();
  await expect(page.getByText(/^0:5\d \/ 1:00$/)).toBeVisible();
  await page.getByRole('link', { name: 'Open replay' }).click();

  // Its mark on the timeline opens it in the list, which leads back to it.
  await page.getByRole('button', { name: 'BasketError: total is NaN' }).click();
  await page.getByRole('link', { name: 'Open issue' }).click();
  await expect(page).toHaveURL(
    new RegExp(`/issues/${issueId}/events/[0-9a-f-]{36}$`),
  );
});

test('a button clicked five times to no effect is ranked in Selectors and leads to its replay', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  const events = recording('Pay now');
  const at = events[0].timestamp + 1_000;
  // What the SDK writes when 7 seconds pass with no change after the clicks.
  events.push({
    type: 5,
    timestamp: at,
    data: {
      tag: 'breadcrumb',
      payload: {
        timestamp: at / 1000,
        type: 'default',
        category: 'ui.slowClickDetected',
        message: 'button#pay',
        data: {
          node: { id: 4, tagName: 'button', textContent: 'Pay now' },
          nodeId: 4,
          endReason: 'timeout',
          timeAfterClickMs: 7000,
          clickCount: 5,
        },
      },
    },
  } as never);
  await sendReplay(request, project.dsn, events);
  await sendReplay(request, project.dsn, recording('Calm page'));

  await page.goto(`/projects/${project.id}/replays`);
  await page.getByRole('tab', { name: 'Selectors' }).click();
  const row = page.getByRole('row').filter({ hasText: 'button#pay' });
  await expect(row).toContainText('1');
  await row.click();

  // Only the replay it was clicked in, with the rage click on its timeline.
  await expect(
    page.getByText('1 replay with dead clicks on button#pay'),
  ).toBeVisible();
  await page.getByRole('row').filter({ hasText: 'Anonymous' }).click();
  await expect(page).toHaveURL(/\/replays\/[0-9a-f-]{36}$/);
  await expect(page.getByText('Rage click', { exact: true })).toBeVisible();
  await expect(
    page.getByRole('button', { name: /^Rage click: / }),
  ).toBeVisible();

  // The list keeps only the replays that had one.
  await page.goto(`/projects/${project.id}/replays?q=has:rage_clicks`);
  await expect(page.getByText('1–1 of 1')).toBeVisible();

  // A page of selectors past the last one leads to the last.
  await page.goto(`/projects/${project.id}/replays?view=selectors&page=5`);
  await expect(
    page.getByRole('row').filter({ hasText: 'button#pay' }),
  ).toBeVisible();
});

test('a rage click opens an issue that shows what was clicked and plays the session, until the project turns it off', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  const rageClick = (selector: string) => {
    const events = recording('Pay now');
    const at = events[0].timestamp + 1_000;
    events.push({
      type: 5,
      timestamp: at,
      data: {
        tag: 'breadcrumb',
        payload: {
          timestamp: at / 1000,
          type: 'default',
          category: 'ui.slowClickDetected',
          message: selector,
          data: {
            node: {
              id: 4,
              tagName: 'button',
              textContent: 'Pay now',
              attributes: {
                id: 'pay',
                'data-sentry-component': 'PayButton',
              },
            },
            nodeId: 4,
            url: 'https://shop.example.com/pay',
            endReason: 'timeout',
            timeAfterClickMs: 7000,
            clickCount: 5,
          },
        },
      },
    } as never);
    return events;
  };
  await sendReplay(request, project.dsn, rageClick('form > button#pay'));
  const issues = `/api/projects/${project.id}/issues?category=frontend`;
  const count = async () =>
    (await (await request.get(issues)).json()).total_count;
  await expect.poll(count).toBe(1);

  // Not an error: the list shows it once its category is asked for.
  await page.goto(`/projects/${project.id}/issues`);
  await expect(page.getByText('No issues found')).toBeVisible();
  await expect(page.getByText('Rage Click')).toHaveCount(0);
  await page.goto(`/projects/${project.id}/issues?q=category:frontend`);
  await page.getByRole('link', { name: /Rage Click/ }).click();

  const evidence = page.locator('#evidence');
  await expect(evidence).toContainText('PayButton');
  await expect(evidence).toContainText('form > button#pay');
  await expect(
    page.frameLocator('#replay iframe').getByText('Pay now'),
  ).toBeVisible();

  await page.goto(`/projects/${project.id}/settings/data`);
  const rage = page.getByRole('switch', { name: 'Rage clicks' });
  await expect(rage).toBeChecked();
  await rage.click();
  await expect(rage).not.toBeChecked();
  await expect(rage).toBeEnabled();
  await page.reload();
  await expect(rage).not.toBeChecked();

  // The replay is still kept; the click in it opens nothing.
  await sendReplay(request, project.dsn, rageClick('a.help'));
  await page.goto(`/projects/${project.id}/replays?q=has:rage_clicks`);
  await expect(page.getByText('1–2 of 2')).toBeVisible();
  expect(await count()).toBe(1);
});

test('a replay deleted from its page is gone, recording and all', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  const replayId = await sendReplay(
    request,
    project.dsn,
    recording('Old session'),
  );
  await sendReplay(request, project.dsn, recording('Kept session'));

  await page.goto(`/projects/${project.id}/replays/${replayId}`);
  await expect(
    page.frameLocator('iframe').getByText('Old session'),
  ).toBeVisible();
  await page.getByRole('button', { name: 'More actions' }).click();
  await page.getByRole('menuitem', { name: 'Delete' }).click();
  const missed: string[] = [];
  page.on('response', (r) => {
    if (r.status() === 404) missed.push(r.url());
  });
  await page
    .getByRole('alertdialog')
    .getByRole('button', { name: 'Delete' })
    .click();

  // Back on the list, with only the other one left.
  await expect(page).toHaveURL(new RegExp(`/projects/${project.id}/replays$`));
  await expect(page.getByText('Replay deleted')).toBeVisible();
  await expect(page.getByText('1–1 of 1')).toBeVisible();
  // The page it was on did not ask for it again on the way out.
  expect(missed).toEqual([]);
  const gone = await page.request.get(
    `/api/projects/${project.id}/replays/${replayId}/recording`,
  );
  expect(gone.status()).toBe(404);

  // Nor is it played from what the browser still had of it.
  await page.goBack();
  await expect(page).toHaveURL(new RegExp(`/replays/${replayId}$`));
  await expect.poll(() => missed.length).toBeGreaterThan(0);
  await expect(page.locator('iframe')).toHaveCount(0);
});

test('a replay still being recorded goes on playing as it grows, and is whole on the next visit', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  const first = recording('First minute');
  const start = first[0].timestamp - 120_000;
  first[0].timestamp = start;
  first[1].timestamp = start;
  first[2].timestamp = start + 60_000;
  const replayId = await sendReplay(request, project.dsn, first);

  await page.clock.install();
  await page.goto(`/projects/${project.id}/replays`);
  await page.getByRole('row').filter({ hasText: '1:00' }).click();
  await expect(page.getByText('0:00 / 1:00')).toBeVisible();
  const position = page.getByRole('slider', { name: 'Position' });
  await position.fill('20000');
  await page.getByRole('button', { name: 'Play' }).click();

  await sendReplay(
    request,
    project.dsn,
    [
      {
        type: 3,
        timestamp: start + 70_000,
        data: { source: 0, texts: [{ id: 4, value: 'Second minute' }] },
      },
      { type: 5, timestamp: start + 90_000, data: {} },
    ],
    { replay_id: replayId, segment_id: 1 },
  );
  // Back on the tab once what it shows is stale: it asks again.
  await page.clock.fastForward(31_000);
  await page.evaluate(() =>
    window.dispatchEvent(new Event('visibilitychange')),
  );
  await expect(page.getByText(/ \/ 1:30$/)).toBeVisible();
  await expect(page.getByRole('button', { name: 'Pause' })).toBeVisible();
  const at = async () => Number(await position.inputValue());
  const then = await at();
  expect(then).toBeGreaterThanOrEqual(20_000);
  await expect.poll(at).toBeGreaterThan(then);

  await page.goBack();
  await expect(page.getByRole('row').filter({ hasText: '1:30' })).toBeVisible();
  await page.clock.fastForward(31_000);
  await page.getByRole('row').filter({ hasText: '1:30' }).click();
  await position.fill('80000');
  await expect(
    page.frameLocator('iframe').getByText('Second minute'),
  ).toBeVisible();
});

test('going straight from one replay to another starts the other from its own beginning', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  const lasting = (seconds: number, text: string) => {
    const events = recording(text);
    events[2].timestamp = events[0].timestamp + seconds * 1000;
    return events;
  };
  await sendReplay(request, project.dsn, lasting(40, 'Page one'));
  await sendReplay(request, project.dsn, lasting(50, 'Page two'));
  const open = (length: string) =>
    page.getByRole('row').filter({ hasText: length }).click();

  await page.goto(`/projects/${project.id}/replays`);
  await open('0:40');
  await expect(page.getByText('0:00 / 0:40')).toBeVisible();
  await page.getByRole('link', { name: 'Replays' }).first().click();
  await open('0:50');
  await page.getByRole('slider', { name: 'Position' }).fill('20000');
  await page.getByRole('button', { name: 'Play' }).click();
  await expect(page.getByRole('button', { name: 'Pause' })).toBeVisible();

  await page.evaluate(() => history.go(-2));
  await expect(page.getByText('0:00 / 0:40')).toBeVisible();
  await expect(
    page.getByRole('button', { name: 'Play', exact: true }),
  ).toBeVisible();
});

test('a feedback plays the session it was sent from and leads to it', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  const replayId = await sendReplay(
    request,
    project.dsn,
    recording('Pay page'),
  );
  await sendFeedback(request, project.dsn, {
    message: 'The pay button does nothing',
    email: 'ana@example.com',
    replayId,
  });

  await page.goto(`/projects/${project.id}/feedback`);
  await expect(page.frameLocator('iframe').getByText('Pay page')).toBeVisible();
  await page.getByRole('link', { name: 'Open replay' }).click();
  await expect(page).toHaveURL(
    new RegExp(`/projects/${project.id}/replays/${replayId}(\\?t=\\d+)?$`),
  );
});

test('a transaction recorded during a replay plays it beside its trace', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  const replayId = await sendReplay(
    request,
    project.dsn,
    recording('Search page'),
  );
  await sendTransaction(request, project.dsn, {
    name: '/search',
    durationMs: 120,
    span: 'GET /api/search',
    op: 'pageload',
    replayId,
  });
  let txnId = '';
  await expect
    .poll(async () => {
      const { items } = await (
        await request.get(`/api/projects/${project.id}/transactions`)
      ).json();
      txnId = items[0]?.id ?? '';
      return txnId;
    })
    .not.toBe('');

  await page.goto(`/projects/${project.id}/performance/${txnId}`);
  await expect(
    page.frameLocator('iframe').getByText('Search page'),
  ).toBeVisible();
  await page.getByRole('link', { name: 'Open replay' }).click();
  await expect(page).toHaveURL(
    new RegExp(`/projects/${project.id}/replays/${replayId}(\\?t=\\d+)?$`),
  );
});

test('a feedback whose replay was not kept shows no replay at all', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  await sendFeedback(request, project.dsn, {
    message: 'Nothing loads',
    email: 'ana@example.com',
    replayId: 'f'.repeat(32),
  });

  await page.goto(`/projects/${project.id}/feedback`);
  await expect(page.getByText('Nothing loads').first()).toBeVisible();
  await expect(page.getByText('Session Replay')).toHaveCount(0);
});

test('a replay that could not be read says so, and is read again on request', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  const replayId = await sendReplay(
    request,
    project.dsn,
    recording('Pay page'),
  );
  await sendFeedback(request, project.dsn, {
    message: 'Slow checkout',
    email: 'ana@example.com',
    replayId,
  });
  let broken = true;
  await page.route('**/recording', (route) =>
    broken
      ? route.fulfill({ status: 500, json: { detail: 'Internal error' } })
      : route.fallback(),
  );

  await page.goto(`/projects/${project.id}/feedback`);
  const retry = page.getByRole('button', { name: 'Try again' });
  await expect(page.getByText('Session Replay')).toBeVisible();
  await expect(page.getByText('Could not load the replay')).toBeVisible({
    timeout: 20_000,
  });
  broken = false;
  await retry.click();
  await expect(page.frameLocator('iframe').getByText('Pay page')).toBeVisible();
});

test('a reader who may not see replays is not shown one, nor asks for it', async ({
  browser,
  request,
}) => {
  const project = await createProject(request);
  const replayId = await sendReplay(
    request,
    project.dsn,
    recording('Pay page'),
  );
  await sendFeedback(request, project.dsn, {
    message: 'Slow checkout',
    email: 'ana@example.com',
    replayId,
  });
  const member = await createMember(request, browser);
  const granted = await request.put(`/api/users/${member.id}/assignments`, {
    data: {
      assignments: [],
      personal: {
        permissions: [{ resource: 'issues', action: 'read' }],
        project_ids: [project.id],
      },
    },
  });
  expect(granted.ok(), await granted.text()).toBe(true);
  const asked: string[] = [];
  member.page.on('request', (r) => {
    if (r.url().includes('/replays/')) asked.push(r.url());
  });

  await member.page.goto(`/projects/${project.id}/feedback`);
  await expect(member.page.getByText('Slow checkout').first()).toBeVisible();
  await member.page.waitForLoadState('networkidle');
  await expect(member.page.getByText('Session Replay')).toHaveCount(0);
  expect(asked).toEqual([]);
});

test('each transaction of one replay opens its clip on its own moment', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  const replayId = await sendReplay(
    request,
    project.dsn,
    recording('Search page'),
    { timestamp: Date.now() / 1000 },
  );
  const send = (name: string, durationMs: number) =>
    sendTransaction(request, project.dsn, {
      name,
      durationMs,
      span: 'GET /api/search',
      op: 'pageload',
      replayId,
    });
  // Both end now: the long one started about ten seconds into the replay.
  await send('/early', 50_000);
  await send('/late', 1_000);
  const ids: Record<string, string> = {};
  await expect
    .poll(async () => {
      const { items } = await (
        await request.get(`/api/projects/${project.id}/transactions`)
      ).json();
      for (const item of items) ids[item.transaction_name] = item.id;
      return Object.keys(ids).length;
    })
    .toBe(2);

  await page.goto(`/projects/${project.id}/performance/${ids['/early']}`);
  await expect(page.getByText(/^0:0\d \/ 1:00$/)).toBeVisible();
  // The same page, now for the other one, without a reload.
  await page.evaluate((href) => {
    history.pushState({}, '', href);
    window.dispatchEvent(new PopStateEvent('popstate'));
  }, `/projects/${project.id}/performance/${ids['/late']}`);
  await expect(page).toHaveURL(new RegExp(ids['/late']));
  await expect(page.getByText(/^0:5\d \/ 1:00$/)).toBeVisible();
});

test('a request opens to what it sent and what came back, and memory is charted', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  const events: object[] = recording('Pay page');
  const start = (events[0] as { timestamp: number }).timestamp;
  const span = (ms: number, payload: object) => ({
    type: 5,
    timestamp: start + ms,
    data: {
      tag: 'performanceSpan',
      payload: {
        startTimestamp: (start + ms) / 1000,
        endTimestamp: (start + ms + 120) / 1000,
        ...payload,
      },
    },
  });
  events.splice(
    2,
    0,
    span(500, {
      op: 'resource.fetch',
      description: 'https://shop.example.com/api/pay',
      data: {
        method: 'POST',
        statusCode: 402,
        request: {
          size: 13,
          headers: { 'content-type': 'application/json' },
          body: { amount: 42 },
        },
        response: { size: 16, headers: {}, body: 'Payment required' },
      },
    }),
    span(1_000, {
      op: 'memory',
      description: 'memory',
      data: { memory: { usedJSHeapSize: 12_000_000 } },
    }),
  );
  const replayId = await sendReplay(request, project.dsn, events);

  await page.goto(`/projects/${project.id}/replays/${replayId}`);
  await page.getByRole('radio', { name: 'Network' }).click();
  const activity = page.getByRole('list', { name: 'Activity' });
  await activity.getByRole('button', { name: /POST 402/ }).click();
  await expect(activity.getByText('application/json')).toBeVisible();
  await expect(activity.getByText('"amount": 42')).toBeVisible();
  await expect(activity.getByText('Payment required')).toBeVisible();

  await page.getByRole('tab', { name: 'Details' }).click();
  await expect(
    page.getByRole('figure', { name: 'Used heap memory' }),
  ).toBeVisible();
});

test('a replay lists its tags and the traces it recorded', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  const trace = 'a'.repeat(32);
  const replayId = await sendReplay(
    request,
    project.dsn,
    recording('Cart page'),
    {
      trace_ids: [trace],
      tags: { page: 'cart' },
      sdk: { name: 'sentry.javascript.react', version: '10.30.0' },
    },
  );
  await sendTransaction(request, project.dsn, {
    name: '/cart',
    durationMs: 340,
    span: 'GET /api/cart',
    op: 'pageload',
    trace,
  });
  await expect
    .poll(
      async () =>
        (
          await (
            await request.get(
              `/api/projects/${project.id}/replays/${replayId}/traces`,
            )
          ).json()
        ).length,
    )
    .toBe(1);

  await page.goto(`/projects/${project.id}/replays/${replayId}`);
  await page.getByRole('tab', { name: 'Details' }).click();
  await expect(page.getByText('sentry.javascript.react')).toBeVisible();
  await expect(
    page.getByRole('term').filter({ hasText: /^page$/ }),
  ).toBeVisible();

  await page.getByRole('link', { name: '/cart' }).click();
  await expect(page).toHaveURL(
    new RegExp(`/projects/${project.id}/performance/[0-9a-f-]{36}$`),
  );
});

/**
 * `recorded-shop.json` is a page really recorded with the SDK's recorder: an
 * inlined stylesheet, a form, a reordered list, rules added from script, a
 * shadow root, frames, a canvas, a resize and a second snapshot.
 */
test('a recorded session is rebuilt at any moment, back as well as forward', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  const late = Date.now() - 60_000 - recordedShop[0].timestamp;
  const replayId = await sendReplay(request, project.dsn, [
    ...recordedShop.map((e) => ({ ...e, timestamp: e.timestamp + late })),
    // Nothing more happened, so the slider reaches past the last change.
    { type: 5, timestamp: Date.now() - 55_000, data: {} },
  ]);
  await page.goto(`/projects/${project.id}/replays/${replayId}`);
  const shop = page.frameLocator('iframe');
  const seek = (ms: number) =>
    page.getByRole('slider', { name: 'Position' }).fill(String(ms));
  const heading = shop.locator('#title');

  // The pointer is over the menu, whose `:hover` rule opens it.
  await seek(700);
  await expect(heading).toHaveText('Shop');
  await expect(shop.locator('#badge #n')).toHaveText('0 items');
  await expect(shop.locator('.drop')).toBeVisible();
  // No script runs in the frame, which alone would hide a canvas.
  await expect
    .poll(async () => (await shop.locator('#canvas').boundingBox())?.width)
    .toBeGreaterThan(20);

  await seek(1700);
  await expect(heading).toHaveText('Shop (3)');
  await expect(shop.locator('.drop')).toBeHidden();
  await expect(shop.locator('#qty')).toHaveValue('3');
  await expect(shop.locator('#gift')).toBeChecked();
  await expect(shop.locator('#size')).toHaveValue('l');
  await expect(shop.locator('#list li')).toHaveText([
    'zero & more',
    'three',
    'two',
  ]);
  await expect(shop.locator('#styled')).toHaveCSS(
    'border-top-color',
    'rgb(0, 0, 255)',
  );
  await expect(shop.locator('#badge #n')).toHaveText('3 items');
  await expect(shop.frameLocator('#frame').locator('#p')).toHaveText(
    'changed in frame',
  );

  // After the second snapshot, in a narrower window.
  await seek(4200);
  await expect(shop.locator('#list li')).toHaveText(['x', 'y']);
  await expect(heading).toHaveCSS('color', 'rgb(255, 165, 0)');

  await seek(700);
  await expect(heading).toHaveText('Shop');
  await expect(shop.locator('#list li')).toHaveText(['one', 'two', 'three']);
  await expect(shop.locator('#late')).toHaveCount(0);
});

test('what a recording leaves unsaid is still shown as it was', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  const start = Date.now() - 60_000;
  const snapshot = (at: number) => ({
    type: 2,
    timestamp: start + at,
    data: {
      node: {
        type: 0,
        id: 1,
        childNodes: [
          {
            type: 2,
            id: 2,
            tagName: 'html',
            attributes: {},
            childNodes: [
              {
                type: 2,
                id: 3,
                tagName: 'body',
                attributes: {},
                childNodes: [
                  {
                    type: 2,
                    id: 4,
                    tagName: 'style',
                    attributes: { _cssText: 'input:focus{color:red}' },
                    childNodes: [],
                  },
                  {
                    type: 2,
                    id: 5,
                    tagName: 'canvas',
                    attributes: { width: '300', height: '150' },
                    childNodes: [],
                  },
                  {
                    type: 2,
                    id: 6,
                    tagName: 'input',
                    attributes: { value: 'typed' },
                    childNodes: [],
                  },
                ],
              },
            ],
          },
        ],
      },
    },
  });
  const change = (at: number, data: object) => ({
    type: 3,
    timestamp: start + at,
    data,
  });
  const replayId = await sendReplay(request, project.dsn, [
    { type: 4, timestamp: start, data: { width: 800, height: 600 } },
    snapshot(0),
    change(1_000, {
      source: 15,
      id: 1,
      styleIds: [1],
      styles: [{ styleId: 1, rules: [{ rule: 'body{color:blue}', index: 0 }] }],
    }),
    change(2_000, { source: 2, type: 5, id: 6 }),
    change(2_500, {
      source: 0,
      attributes: [{ id: 5, attributes: { width: '200' } }],
    }),
    snapshot(3_000),
    change(4_000, { source: 2, type: 6, id: 6 }),
    change(5_000, { source: 3, id: 1, x: 0, y: 0 }),
  ]);
  await page.goto(`/projects/${project.id}/replays/${replayId}`);
  const shown = page.frameLocator('iframe');
  const seek = (ms: number) =>
    page.getByRole('slider', { name: 'Position' }).fill(String(ms));
  const canvas = () =>
    shown.locator('canvas').evaluate((e: HTMLElement) => e.offsetWidth);
  const red = 'rgb(255, 0, 0)';

  // A canvas nothing was drawn on yet takes its room, and only that.
  await expect.poll(canvas).toBe(300);
  // A stylesheet adopted a second in is not there from the start.
  await expect(shown.locator('body')).toHaveCSS('color', 'rgb(0, 0, 0)');
  await seek(1_500);
  await expect(shown.locator('body')).toHaveCSS('color', 'rgb(0, 0, 255)');
  await seek(2_700);
  await expect.poll(canvas).toBe(200);
  await expect(shown.locator('input')).toHaveCSS('color', red);

  // A second snapshot does not say which field has the focus: what happened
  // before it does, also when the player goes straight there.
  await page.reload();
  await seek(3_500);
  await expect(shown.locator('input')).toHaveCSS('color', red);
  await seek(4_500);
  await expect(shown.locator('input')).not.toHaveCSS('color', red);
});

test('a hostile recording runs nothing, and a broken one still plays', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  const start = Date.now() - 60_000;
  const attack = 'top.pwned = 1';
  let id = 10;
  const element = (
    tagName: string,
    attributes = {},
    childNodes: object[] = [],
  ) => ({
    type: 2,
    id: id++,
    tagName,
    attributes,
    childNodes,
  });
  const text = (textContent: string) => ({ type: 3, id: id++, textContent });
  const body = element('body', { onload: attack }, [
    text('Still here'),
    element('script', {}, [text(attack)]),
    element('img', { src: 'data:,x', onerror: attack }),
    element('iframe', { src: `javascript:${attack}` }),
    element('iframe', { srcdoc: `<script>${attack}</script>` }),
    element('object', { data: `data:text/html,<script>${attack}</script>` }),
    element('meta', { 'http-equiv': 'refresh', content: '0;url=/login' }),
    element('link', { href: 'data:text/css,body{}', rel: 'stylesheet' }),
    element('link', { href: 'data:text/css,body{}', rel: 'preload' }),
    element('video', {
      rr_mediaState: 'paused',
      rr_mediaCurrentTime: '1e400',
    }),
    element('not a tag', { 'not an attribute': 'x' }),
    null as unknown as object,
  ]);
  const replayId = await sendReplay(request, project.dsn, [
    { type: 4, timestamp: start, data: { width: 800, height: 600 } },
    {
      type: 2,
      timestamp: start,
      data: {
        node: { type: 0, id: 1, childNodes: [element('html', {}, [body])] },
      },
    },
    { type: 3, timestamp: start + 100, data: null },
    { type: 3, timestamp: start + 200, data: { source: 1, positions: 7 } },
    { type: 3, timestamp: start + 250, data: { source: 1, positions: [null] } },
    { type: 3, timestamp: start + 300, data: { source: 0, adds: [null] } },
    {
      type: 3,
      timestamp: start + 400,
      data: {
        source: 0,
        adds: [{ parentId: body.id, nextId: null, node: text('And after') }],
      },
    },
    { type: 3, timestamp: start + 2000, data: { source: 8, id: 999 } },
  ]);

  await page.goto(`/projects/${project.id}/replays/${replayId}`);
  const frame = page.frameLocator('iframe').first();
  await expect(frame.getByText('Still here')).toBeVisible();
  await page.getByRole('button', { name: 'Play' }).click();
  await expect(frame.getByText('And after')).toBeVisible();
  await expect(page.getByText('0:02 / 0:02')).toBeVisible();

  expect(await page.evaluate(() => 'pwned' in window)).toBe(false);
  // Of its links, only the stylesheet is followed, whatever it names first.
  await expect(frame.locator('link[href]')).toHaveCount(1);
  await expect(page.locator('iframe').first()).toHaveAttribute(
    'sandbox',
    'allow-same-origin',
  );
});

/** The colour on screen: the player shows one video at a time. */
function colour(page: Page) {
  return page.evaluate(() => {
    const video = [...document.querySelectorAll('video')].find(
      (v) => v.style.visibility === 'visible',
    );
    if (!video) return 'nothing';
    const canvas = document.createElement('canvas');
    canvas.width = canvas.height = 1;
    const paint = canvas.getContext('2d');
    if (!paint) return 'nothing';
    paint.drawImage(video, 0, 0, 1, 1);
    const [red, green, blue, alpha] = paint.getImageData(0, 0, 1, 1).data;
    if (alpha === 0) return 'nothing';
    const most = Math.max(red, green, blue);
    return most === red ? 'red' : most === green ? 'green' : 'blue';
  });
}

test('a phone replay plays its videos one after another, and any moment of them', async ({
  page,
  request,
}) => {
  // Four seconds each: red then green, and blue.
  const video = (name: string) =>
    readFileSync(new URL(`./fixtures/${name}.mp4`, import.meta.url));
  const project = await createProject(request);
  const start = Date.now() - 60_000;
  const crumb = (ms: number, payload: object) => ({
    type: 5,
    timestamp: start + ms,
    data: {
      tag: 'breadcrumb',
      payload: { timestamp: (start + ms) / 1000, type: 'default', ...payload },
    },
  });
  const replayId = await sendMobileReplay(request, project.dsn, start, [
    {
      video: video('screen-red-green'),
      duration: 4_000,
      events: [
        crumb(3_000, { category: 'ui.tap', message: 'pay_button' }),
        crumb(3_500, { category: 'navigation', data: { to: 'PayActivity' } }),
      ],
    },
    {
      video: video('screen-blue'),
      duration: 4_000,
      events: [
        crumb(6_000, { category: 'device.battery', data: { level: 41 } }),
      ],
    },
  ]);

  await page.goto(`/projects/${project.id}/replays/${replayId}`);
  await expect(page.getByText('0:00 / 0:08')).toBeVisible();
  await expect(page.getByText('HomeActivity').first()).toBeVisible();
  await expect.poll(() => colour(page)).toBe('red');
  // A video has no quiet stretches the player knows of.
  await expect(page.getByText('Skip inactivity')).toHaveCount(0);

  // Forward into the next video, and back into the one before.
  const activity = page.getByRole('list', { name: 'Activity' });
  await activity.getByRole('button', { name: /Battery/ }).click();
  await expect.poll(() => colour(page)).toBe('blue');
  await expect(page.getByText('PayActivity').first()).toBeVisible();
  await activity.getByRole('button', { name: /pay_button/ }).click();
  await expect.poll(() => colour(page)).toBe('green');

  await page.getByRole('button', { name: 'Play' }).click();
  await expect(page.getByText('0:08 / 0:08')).toBeVisible({ timeout: 10_000 });
  expect(await colour(page)).toBe('blue');
});

for (const paints of ['no picture', 'another picture']) {
  test(`a phone video that shows ${paints} when moved is run to the moment instead`, async ({
    page,
    request,
  }) => {
    // Chrome on a Mac loses the frames of some iPhone videos when they are
    // moved, and only shows them played from their start. This browser shows
    // them all, so here a moved video says what Chrome's does, and draws
    // nothing until it goes back to its start.
    await page.addInitScript((silent) => {
      const moved = new WeakSet<object>();
      const time = Object.getOwnPropertyDescriptor(
        HTMLMediaElement.prototype,
        'currentTime',
      ) as PropertyDescriptor;
      Object.defineProperty(HTMLMediaElement.prototype, 'currentTime', {
        ...time,
        set(value: number) {
          // Its first frame is the one it shows, right for the first second.
          if (value >= 1) moved.add(this);
          else moved.delete(this);
          time.set?.call(this, value);
        },
      });
      const frame = HTMLVideoElement.prototype.requestVideoFrameCallback;
      HTMLVideoElement.prototype.requestVideoFrameCallback = function (done) {
        return frame.call(this, (now, metadata) => {
          if (!moved.has(this)) done(now, metadata);
          else if (silent) this.requestVideoFrameCallback(done);
          else done(now, { ...metadata, mediaTime: 0 });
        });
      };
      const draw = CanvasRenderingContext2D.prototype.drawImage;
      CanvasRenderingContext2D.prototype.drawImage = function (
        this: CanvasRenderingContext2D,
        ...args: unknown[]
      ) {
        if (!moved.has(args[0] as object)) draw.apply(this, args as never);
      } as typeof draw;
    }, paints === 'no picture');
    const project = await createProject(request);
    const replayId = await sendMobileReplay(
      request,
      project.dsn,
      Date.now() - 60_000,
      [
        {
          video: readFileSync(
            new URL('./fixtures/screen-red-green.mp4', import.meta.url),
          ),
          duration: 4_000,
          events: [],
        },
      ],
    );

    await page.goto(`/projects/${project.id}/replays`);
    await page.getByRole('row').filter({ hasText: '0:04' }).click();
    await expect(page).toHaveURL(new RegExp(replayId.slice(0, 8)));
    await expect.poll(() => colour(page)).toBe('red');
    const position = page.getByRole('slider', { name: 'Position' });
    const at = () =>
      page.evaluate(() => document.querySelector('video')?.currentTime ?? 0);
    await position.fill('3000');
    await expect.poll(() => colour(page)).toBe('green');
    // It stops there, and goes back.
    await expect
      .poll(() =>
        page.evaluate(() => document.querySelector('video')?.paused ?? false),
      )
      .toBe(true);
    expect(await at()).toBeGreaterThanOrEqual(3);
    expect(await at()).toBeLessThan(3.5);
    await position.fill('500');
    await expect.poll(() => colour(page)).toBe('red');

    await position.fill('3000');
    await page.getByRole('button', { name: 'Play' }).click();
    await expect(page.getByText('0:04 / 0:04')).toBeVisible({
      timeout: 10_000,
    });
    expect(await colour(page)).toBe('green');

    // Left while a moved video is still being checked, nothing goes on.
    await position.fill('500');
    await expect.poll(() => colour(page)).toBe('red');
    await page.evaluate(() => {
      const video = document.querySelector('video') as HTMLVideoElement;
      const frames = window.requestAnimationFrame;
      Object.assign(window, { settled: 0 });
      video.addEventListener('seeked', () => history.back(), { once: true });
      window.requestAnimationFrame = (step) => {
        if (!video.isConnected) (window as { settled?: number }).settled! += 1;
        return frames.call(window, step);
      };
    });
    await position.fill('3000');
    await expect(page.locator('video')).toHaveCount(0);
    await page.waitForTimeout(500);
    const settled = () =>
      page.evaluate(() => (window as { settled?: number }).settled ?? 0);
    const before = await settled();
    await page.waitForTimeout(500);
    expect((await settled()) - before).toBeLessThan(5);
  });
}

test('the list is sorted by a column and searched by what a replay says', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  const lasting = (seconds: number) => {
    const events = recording('Any page');
    events[2].timestamp = events[0].timestamp + seconds * 1000;
    return events;
  };
  const send = (seconds: number, email: string, plan: string) =>
    sendReplay(request, project.dsn, lasting(seconds), {
      user: { email },
      tags: { plan },
    });
  await send(20, 'middle@example.com', 'enterprise');
  await send(50, 'longest@example.com', 'free');
  await send(5, 'shortest@example.com', 'free');

  await page.goto(`/projects/${project.id}/replays`);
  const users = page.getByRole('row').getByText(/@example\.com/);
  // A menu opened on the skeleton's header would go with it.
  await expect(users).toHaveCount(3);
  await page.getByRole('button', { name: 'Duration' }).click();
  await page.getByRole('button', { name: 'Highest first' }).click();
  await expect(users).toHaveText([
    'longest@example.com',
    'middle@example.com',
    'shortest@example.com',
  ]);
  // The address keeps the order.
  await page.reload();
  await expect(users.first()).toHaveText('longest@example.com');

  const search = page.getByPlaceholder('Search by URL, user or tag...');
  await search.fill('enterprise');
  await search.press('Enter');
  await expect(users).toHaveText(['middle@example.com']);
});

test('the timeline and the activity beside it are the same events', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  const events: object[] = recording('Pay page');
  const start = (events[0] as { timestamp: number }).timestamp;
  (events[2] as { timestamp: number }).timestamp = start + 60_000;
  const custom = (ms: number, tag: string, payload: object) => ({
    type: 5,
    timestamp: start + ms,
    data: { tag, payload: { timestamp: (start + ms) / 1000, ...payload } },
  });
  const request200 = (ms: number, path: string) =>
    custom(ms, 'performanceSpan', {
      op: 'resource.fetch',
      description: `https://shop.example.com${path}`,
      startTimestamp: (start + ms) / 1000,
      endTimestamp: (start + ms + 50) / 1000,
      data: { method: 'GET', statusCode: 200 },
    });
  const click = (ms: number, message: string) =>
    custom(ms, 'breadcrumb', { category: 'ui.click', message });
  events.splice(
    2,
    0,
    request200(1_000, '/api/one'),
    request200(2_000, '/api/two'),
    click(20_000, 'button#first'),
    click(20_100, 'button#second'),
    custom(30_000, 'performanceSpan', {
      op: 'navigation.push',
      description: 'https://shop.example.com/pay',
      startTimestamp: (start + 30_000) / 1000,
      endTimestamp: (start + 30_000) / 1000,
    }),
    click(40_000, 'button#third'),
  );
  const replayId = await sendReplay(request, project.dsn, events);
  await page.goto(`/projects/${project.id}/replays/${replayId}`);
  const activity = page.getByRole('list', { name: 'Activity' });
  const open = activity.locator('[aria-expanded=true]');

  // Requests that went well are one row until asked for.
  await expect(activity.getByText('/api/one')).toHaveCount(0);
  await activity.getByRole('button', { name: /2 requests/ }).click();
  await expect(activity.getByText('/api/one')).toBeVisible();
  await activity.getByRole('button', { name: /2 requests/ }).click();

  // A mark goes to its moment and opens its row, whatever the filter hid.
  await page.getByRole('radio', { name: 'Network' }).click();
  await page.getByRole('button', { name: 'Click: button#third' }).click();
  await expect(open).toContainText('button#third');
  await expect(page.getByText('0:40 / 1:00')).toBeVisible();

  // Two too close to tell apart are one mark that asks which.
  await page.getByRole('button', { name: '2 events' }).click();
  await page
    .getByRole('dialog')
    .getByRole('button', { name: /button#second/ })
    .click();
  await expect(open).toContainText('button#second');
  await expect(page.getByText('0:20 / 1:00')).toBeVisible();

  // The address leads to any of the pages gone through.
  await page.getByRole('button', { name: 'Pages visited' }).click();
  await page.getByRole('menuitem', { name: /pay/ }).click();
  await expect(page.getByText('0:30 / 1:00')).toBeVisible();
  // Its menu hands the focus back once closed, and Space belongs to what has it.
  await expect(
    page.getByRole('button', { name: 'Pages visited' }),
  ).toBeFocused();

  // The keyboard drives it from anywhere on the page.
  await page.locator('h1').click();
  await page.keyboard.press('ArrowRight');
  await expect(page.getByText('0:40 / 1:00')).toBeVisible();
  await page.keyboard.press('Space');
  await expect(page.getByRole('button', { name: 'Pause' })).toBeVisible();
});

test('a mark leads back to its row as often as it is chosen', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  const events: object[] = recording('Long form');
  const start = (events[0] as { timestamp: number }).timestamp;
  const crumb = (ms: number, category: string, message: string) => ({
    type: 5,
    timestamp: start + ms,
    data: {
      tag: 'breadcrumb',
      payload: { timestamp: (start + ms) / 1000, category, message },
    },
  });
  events.splice(
    2,
    0,
    crumb(100, 'ui.click', 'button#start'),
    ...Array.from({ length: 80 }, (_, i) =>
      crumb(200 + i * 10, 'ui.input', `input#field-${i}`),
    ),
  );
  const replayId = await sendReplay(request, project.dsn, events);
  await page.goto(`/projects/${project.id}/replays/${replayId}`);
  const activity = page.getByRole('list', { name: 'Activity' });
  const row = activity.getByRole('button', { name: /button#start/ });
  const mark = page.getByRole('button', { name: 'Click: button#start' });

  await mark.click();
  await expect(row).toBeInViewport();
  await activity.getByText('input#field-79').scrollIntoViewIfNeeded();
  await expect(row).not.toBeInViewport();
  await mark.click();
  await expect(row).toBeInViewport();
});

test('someone who may see replays but not issues or performance still plays one', async ({
  browser,
  request,
}) => {
  const project = await createProject(request);
  const replayId = await sendReplay(
    request,
    project.dsn,
    recording('Checkout total 42'),
  );
  const member = await createMember(request, browser);
  const granted = await request.put(`/api/users/${member.id}/assignments`, {
    data: {
      assignments: [],
      personal: {
        permissions: [{ resource: 'replays', action: 'read' }],
        project_ids: [project.id],
      },
    },
  });
  expect(granted.ok(), await granted.text()).toBe(true);
  const refused: string[] = [];
  member.page.on('response', (response) => {
    if (response.status() === 403) refused.push(response.url());
  });

  await member.page.goto(`/projects/${project.id}/replays/${replayId}`);
  await expect(
    member.page.frameLocator('iframe').getByText('Checkout total 42'),
  ).toBeVisible();
  await member.page.waitForLoadState('networkidle');
  expect(refused).toEqual([]);
});

import {
  createProject,
  expect,
  sendError,
  sendFeedback,
  sendLogs,
  sendMetrics,
  sendTransaction,
  test,
} from './support';

// What an SDK sends besides errors, each read back where the dashboard
// promises to show it.

test('an error tagged with a release is listed as that release’s new issue', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  await sendError(request, project.dsn, {
    type: 'CheckoutCrash',
    value: 'after deploy',
    release: 'shop@2.4.0',
  });

  await page.goto(`/projects/${project.id}/releases`);
  await page.getByText('shop@2.4.0').click();

  await expect(page.getByRole('heading', { level: 1 })).toHaveText('2.4.0');
  await expect(
    page.getByRole('link', { name: /CheckoutCrash: after deploy/ }),
  ).toBeVisible();
});

test('a transaction shows up with its duration and its spans', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  await sendTransaction(request, project.dsn, {
    name: 'GET /checkout',
    durationMs: 800,
    span: 'SELECT * FROM carts',
  });

  await page.goto(`/projects/${project.id}/performance`);
  const row = page.getByRole('row').filter({ hasText: 'GET /checkout' });
  await expect(row.getByRole('cell', { name: '800 ms' }).first()).toBeVisible();

  await row.click();
  await expect(page.getByRole('heading', { level: 1 })).toHaveText(
    'GET /checkout',
  );
  // The slowest sample opens its trace, where the span is.
  await page.getByRole('link', { name: '800 ms' }).click();
  await expect(page.getByText('SELECT * FROM carts').first()).toBeVisible();
});

test('the Jobs switch narrows the figures and the endpoints to jobs, after a reload too', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  await sendTransaction(request, project.dsn, {
    name: 'GET /checkout',
    durationMs: 800,
    span: 'SELECT * FROM carts',
  });
  await sendTransaction(request, project.dsn, {
    name: 'send_receipt',
    durationMs: 300,
    span: 'SMTP send',
    op: 'queue.process',
  });

  await page.goto(`/projects/${project.id}/performance`);
  const rows = page.getByRole('row');
  await expect(rows.filter({ hasText: 'GET /checkout' })).toBeVisible();
  await expect(rows.filter({ hasText: 'send_receipt' })).toBeVisible();

  await page.getByRole('radio', { name: 'Jobs' }).click();
  const p50 = page.locator('dl > div').filter({
    has: page.getByRole('term').getByText('p50', { exact: true }),
  });
  const narrowed = async () => {
    await expect(rows.filter({ hasText: 'send_receipt' })).toBeVisible();
    await expect(rows.filter({ hasText: 'GET /checkout' })).toHaveCount(0);
    // The project's p50 is the job's own, not the middle of both.
    await expect(p50.getByRole('definition').first()).toHaveText('300 ms');
  };
  await narrowed();

  await page.reload();
  await expect(page.getByRole('radio', { name: 'Jobs' })).toBeChecked();
  await narrowed();
});

test('the Queries tab groups a query run with other values and opens where it runs', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  for (const id of [1, 2]) {
    await sendTransaction(request, project.dsn, {
      name: 'GET /checkout',
      durationMs: 100 * id,
      span: `SELECT * FROM carts WHERE id = ${id}`,
    });
  }

  await page.goto(`/projects/${project.id}/performance`);
  await page.getByRole('tab', { name: 'Queries' }).click();
  await page.reload();
  const row = page
    .getByRole('row')
    .filter({ hasText: 'SELECT * FROM carts WHERE id = %s' });
  // Both runs in one row, the tab kept across the reload.
  await expect(row).toHaveCount(1);
  await expect(row.getByRole('cell', { name: '2', exact: true })).toBeVisible();

  await row.click();
  await expect(page.getByRole('heading', { level: 1 })).toHaveText(
    'SELECT * FROM carts WHERE id = %s',
  );
  await expect(
    page.getByRole('link', { name: /GET \/checkout/ }).first(),
  ).toBeVisible();
  await expect(
    page.getByText('SELECT * FROM carts WHERE id = 2'),
  ).toBeVisible();
});

test('the overview lists the queries that take the most time and opens one', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  await sendTransaction(request, project.dsn, {
    name: 'GET /carts',
    durationMs: 200,
    span: 'SELECT * FROM carts WHERE id = 7',
  });

  await page.goto(`/projects/${project.id}/performance`);
  const panel = page
    .getByRole('heading', { name: 'Queries by time spent' })
    .locator('xpath=ancestor::section[1]');
  await panel.getByRole('link', { name: /FROM carts/ }).click();
  await expect(page.getByRole('heading', { level: 1 })).toHaveText(
    'SELECT * FROM carts WHERE id = %s',
  );

  // With the endpoints searched by name, all queries still lists the query:
  // the name is not searched for among the query shapes.
  await page.goto(`/projects/${project.id}/performance?q=carts%20GET`);
  await page.getByRole('button', { name: 'All queries' }).click();
  await expect(
    page.getByRole('row').filter({ hasText: 'FROM carts' }),
  ).toHaveCount(1);
});

// The queries panel asked for the whole height of the column it shares with
// the figures, and the strip gave up more than half of its own to make room.
test('the overview shows its figures whole', async ({ page, request }) => {
  const project = await createProject(request);
  await sendTransaction(request, project.dsn, {
    name: 'GET /carts',
    durationMs: 200,
    span: 'SELECT * FROM carts WHERE id = 7',
  });

  await page.goto(`/projects/${project.id}/performance`);
  const p50 = page.getByRole('term').getByText('p50', { exact: true });
  await expect(p50).toBeVisible();
  // Not clipped: the strip is as tall as its cells.
  expect(
    await page
      .locator('dl')
      .filter({ has: p50 })
      .evaluate((strip) => strip.scrollHeight <= strip.clientHeight),
  ).toBeTruthy();
});

test('the Queries tab ranks by the slowest run when asked', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  // Often and fast against once and slow: the most time in all is not the
  // slowest run.
  for (const id of [1, 2, 3, 4]) {
    await sendTransaction(request, project.dsn, {
      name: 'GET /carts',
      durationMs: 100,
      span: `SELECT * FROM carts WHERE id = ${id}`,
    });
  }
  await sendTransaction(request, project.dsn, {
    name: 'GET /orders',
    durationMs: 300,
    span: 'SELECT * FROM orders WHERE id = 1',
  });
  const first = page.getByRole('row').nth(1);

  await page.goto(`/projects/${project.id}/performance?view=queries`);
  await expect(first).toContainText('FROM carts');

  // The other way round: the least time in all first.
  await page.getByRole('button', { name: /Time spent/ }).click();
  await page.getByRole('button', { name: /Least first/ }).click();
  await expect(first).toContainText('FROM orders');
  await expect(page).toHaveURL(/sort=time_spent(&|$)/);

  await page.goto(`/projects/${project.id}/performance?view=queries&sort=-max`);
  await expect(first).toContainText('FROM orders');
});

test('logs can be searched by their message', async ({ page, request }) => {
  const project = await createProject(request);
  await sendLogs(request, project.dsn, [
    { level: 'error', body: 'payment provider timed out' },
    { level: 'info', body: 'cache warmed' },
  ]);

  await page.goto(`/projects/${project.id}/logs`);
  const lines = page.getByRole('list', { name: 'Log lines' });
  await expect(lines.getByRole('listitem')).toHaveCount(2);

  const search = page.getByRole('combobox', { name: /Filter by/ });
  await search.fill('payment');
  await search.press('Enter');
  await expect(lines.getByRole('listitem')).toHaveCount(1);
  await expect(lines).toContainText('payment provider timed out');
});

test('logs can be narrowed to one environment and a line opens in place', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  await sendLogs(request, project.dsn, [
    {
      level: 'error',
      body: 'payment provider timed out',
      environment: 'production',
    },
    { level: 'info', body: 'cache warmed', environment: 'staging' },
  ]);

  await page.goto(`/projects/${project.id}/logs`);
  const lines = page.getByRole('list', { name: 'Log lines' });
  await expect(lines.getByRole('listitem')).toHaveCount(2);

  await page.getByRole('button', { name: 'Environment' }).click();
  await page.getByRole('menuitem', { name: 'production' }).click();
  await expect(lines.getByRole('listitem')).toHaveCount(1);
  await expect(lines).toContainText('payment provider timed out');

  // Kept in the address, so a reload or a shared link keeps it.
  await page.reload();
  await expect(lines.getByRole('listitem')).toHaveCount(1);

  const line = lines.getByRole('listitem');
  await line
    .getByRole('button', { name: /payment provider timed out/ })
    .click();
  await expect(
    line
      .getByRole('region', { name: 'sentry' })
      .getByRole('definition')
      .getByText('production', { exact: true }),
  ).toBeVisible();
});

// #649: a long attribute value, a stack trace above all, was cut to one line
// with an ellipsis; only copying it showed the rest. It opens in full below
// its row, line breaks kept; a value that fits stays a plain line.
test('a long log attribute opens in full, line breaks kept', async ({
  page,
  request,
}) => {
  // The card unfolds as it opens, and a row that moves under a click misses it.
  await page.emulateMedia({ reducedMotion: 'reduce' });
  const project = await createProject(request);
  const message =
    `connection to server at "db.internal" (10.0.0.12), port 5432 failed: ${'remaining connection slots are reserved '.repeat(3)}`.trim();
  const stacktrace = [
    `DatabaseError: ${message}`,
    '    at connect (/app/src/db/pool.ts:42:17)',
    '    at handler (/app/src/orders/create.ts:118:9)',
  ].join('\n');
  await sendLogs(request, project.dsn, [
    {
      level: 'error',
      body: 'order failed',
      attributes: {
        'exception.message': message,
        'exception.stacktrace': stacktrace,
        'exception.type': 'DatabaseError',
      },
    },
  ]);

  await page.goto(`/projects/${project.id}/logs`);
  const line = page
    .getByRole('list', { name: 'Log lines' })
    .getByRole('listitem');
  await line.getByRole('button', { name: /order failed/ }).click();
  const card = line.getByRole('region', { name: 'exception' });

  // Each long one, a single line too wide or a few short ones, opens from
  // anywhere on its row, its key too.
  for (const [key, value] of [
    ['message', message],
    ['stacktrace', stacktrace],
  ]) {
    // Aimed at the key, left of the button whose hit area covers it.
    const opens = card.getByRole('button', { name: value, exact: true });
    const at = await opens.boundingBox();
    const name = await card.getByText(key, { exact: true }).boundingBox();
    if (!at || !name) throw new Error(`no row for ${key}`);
    await opens.click({ position: { x: name.x + 5 - at.x, y: 8 } });
    // innerText folds line breaks unless the opened value keeps them.
    await expect(card.getByRole('definition').locator('pre')).toHaveJSProperty(
      'innerText',
      value,
    );
    await opens.click();
    await expect(card.locator('pre')).toHaveCount(0);
  }
  // One that fits is not a control.
  await expect(
    card.getByRole('button', { name: 'DatabaseError', exact: true }),
  ).toHaveCount(0);
});

test('opening another line keeps it where it was clicked', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  await sendLogs(
    request,
    project.dsn,
    Array.from({ length: 40 }, (_, i) => ({
      level: 'info',
      body: `line ${i}`,
      environment: 'production',
    })),
  );

  await page.goto(`/projects/${project.id}/logs`);
  const rows = page
    .getByRole('list', { name: 'Log lines' })
    .getByRole('listitem');
  await expect(rows).toHaveCount(40);
  const row = (n: number) => rows.nth(n).locator('> button');

  // One line open near the top, then scrolled down to another.
  await row(1).click();
  await expect(row(1)).toHaveAttribute('aria-expanded', 'true');
  await row(25).scrollIntoViewIfNeeded();
  const before = (await row(25).boundingBox())?.y ?? Number.NaN;

  // Opening it closes the first: what disappears above must not move the
  // line out from under the pointer.
  await row(25).click();
  await expect(row(25)).toHaveAttribute('aria-expanded', 'true');
  await expect(row(1)).toHaveAttribute('aria-expanded', 'false');
  const after = (await row(25).boundingBox())?.y ?? Number.NaN;
  expect(Math.abs(after - before)).toBeLessThan(2);
});

test('resolved feedback leaves the inbox', async ({ page, request }) => {
  const project = await createProject(request);
  await sendFeedback(request, project.dsn, {
    message: 'the checkout button does nothing',
    email: 'buyer@example.com',
  });

  await page.goto(`/projects/${project.id}/feedback`);
  const inbox = page.getByRole('list', { name: 'User Feedback' });
  await expect(inbox).toContainText('the checkout button does nothing');
  await page.getByRole('button', { name: /^Resolve/ }).click();
  await expect(inbox).toHaveCount(0);

  // And still after a reload, from the server.
  await page.reload();
  await expect(inbox).toHaveCount(0);
  await page.getByRole('tab', { name: 'Resolved' }).click();
  await expect(inbox).toContainText('the checkout button does nothing');
});

test('feedback resolved from every project is found and reopened there', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  await sendFeedback(request, project.dsn, {
    message: 'the cart empties itself',
    email: 'buyer@example.com',
  });

  // Read from the address: each row names its project whatever is picked.
  const picked = (url: URL) =>
    url.searchParams.get('project')?.replaceAll('"', '') === `${project.id}`;
  await page.goto(`/issues?tab=feedback&project=${project.id}`);
  const inbox = page.getByRole('list', { name: 'User Feedback' });
  await expect(inbox).toContainText('the cart empties itself');
  await page.getByRole('button', { name: /^Resolve/ }).click();
  await expect(inbox).toHaveCount(0);

  await page.getByRole('radio', { name: 'Resolved' }).click();
  await expect(inbox).toContainText('the cart empties itself');
  await expect(page).toHaveURL(picked);
  await page.getByRole('button', { name: /^Unresolve/ }).click();
  await expect(inbox).toHaveCount(0);

  await page.getByRole('radio', { name: 'Inbox' }).click();
  await expect(inbox).toContainText('the cart empties itself');
  await expect(page).toHaveURL(picked);
});

test('a metric is listed, opens on its page, splits by an attribute, filters by it, and its samples lead to their trace', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  await sendMetrics(request, project.dsn, [
    {
      name: 'jobs.processed',
      type: 'counter',
      value: 1,
      attributes: { queue: 'emails' },
    },
    {
      name: 'jobs.processed',
      type: 'counter',
      value: 1,
      attributes: { queue: 'emails' },
    },
    {
      name: 'jobs.processed',
      type: 'counter',
      value: 5,
      attributes: { queue: 'sms' },
    },
  ]);

  await page.goto(`/projects/${project.id}/metrics`);
  // The list counts the window's samples of each metric.
  const listed = page.getByRole('row', { name: /jobs\.processed/ });
  await expect(listed).toContainText('3');
  await listed.click();
  await expect(page).toHaveURL(
    /\/metrics\/summary\?metric=counter%3Ajobs\.processed/,
  );
  await expect(
    page.getByRole('figure', { name: /Sum of jobs\.processed/ }),
  ).toBeVisible();

  const samples = page
    .locator('section')
    .filter({ has: page.getByRole('heading', { name: 'Samples' }) });
  // The header and the three samples.
  await expect(samples.getByRole('row')).toHaveCount(4);

  // An attribute in the rail splits the chart, and the panel under it sums
  // each value over the window.
  await page.getByRole('button', { name: 'queue', exact: true }).click();
  await expect(page).toHaveURL(/group=queue/);
  const byQueue = page
    .locator('section')
    .filter({ has: page.getByRole('heading', { name: 'By queue' }) });
  await expect(byQueue.getByRole('row', { name: /emails/ })).toContainText('2');
  await expect(byQueue.getByRole('row', { name: /sms/ })).toContainText('5');

  await page.getByRole('combobox', { name: /Filter by/ }).fill('queue:sms');
  await page.keyboard.press('Enter');
  await expect(samples.getByRole('row')).toHaveCount(2);
  await expect(samples.getByRole('row').nth(1)).toContainText('5');

  // Kept in the address, so a reload or a shared link keeps it.
  await page.reload();
  await expect(samples.getByRole('row')).toHaveCount(2);

  // A sample opens in place, with what else its trace holds.
  await samples.getByRole('button', { name: /^5/ }).click();
  await expect(samples).toContainText('In this trace');
  await samples.getByRole('link', { name: /logs?$/ }).click();
  await expect(page).toHaveURL(/\/logs\?trace=[0-9a-f]{32}/);
});

test('a monitor made from the metric on screen opens the alerts form filled in, and is listed under alerts', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  await sendMetrics(request, project.dsn, [
    {
      name: 'jobs.processed',
      type: 'counter',
      value: 3,
      attributes: { queue: 'emails' },
    },
  ]);

  await page.goto(
    `/projects/${project.id}/metrics/summary?metric=counter:jobs.processed&q=queue:emails`,
  );
  await page.getByRole('link', { name: 'Create monitor' }).click();
  // The alerts' form, on the query that was on screen.
  await expect(page).toHaveURL(/\/alerts\/new\?type=metric_monitor/);
  await expect(page.getByPlaceholder('queue:emails route:/pay')).toHaveValue(
    'queue:emails',
  );
  await page.getByPlaceholder('Slow checkout').fill('Email backlog');
  await page.getByLabel('Threshold').fill('100');
  await page.getByRole('button', { name: 'Create monitor' }).click();

  await expect(page).toHaveURL(/\/alerts\?view=monitors/);
  const row = page.getByRole('link', { name: /Email backlog/ });
  await expect(row).toContainText('jobs.processed');
  await expect(row).toContainText('above 100 over 5 min');
  await expect(row).toContainText('queue:emails');
});

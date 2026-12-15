import { createServer } from 'node:http';
import type { AddressInfo } from 'node:net';
import { createProject, expect, sendError, test, unique } from './support';

/** An HTTP endpoint that records what Rustrak POSTs to it. */
async function webhookReceiver() {
  const bodies: string[] = [];
  const server = createServer((req, res) => {
    let body = '';
    req.on('data', (chunk) => {
      body += chunk;
    });
    req.on('end', () => {
      bodies.push(body);
      res.end('ok');
    });
  });
  await new Promise<void>((done) => server.listen(0, '127.0.0.1', done));
  const { port } = server.address() as AddressInfo;
  return {
    url: `http://127.0.0.1:${port}/hook`,
    bodies,
    close: () => server.close(),
  };
}

// The point of an error tracker: someone hears about a new error without
// watching the dashboard.
test('a new-issue alert posts the issue to its webhook', async ({
  page,
  request,
}) => {
  const receiver = await webhookReceiver();
  const project = await createProject(request);
  const channel = unique('ops-hook');
  const alert = unique('New issues to ops');

  // Channels are shared by every project; the journey is the alert, so the
  // channel is setup.
  const created = await request.post('/api/integrations', {
    data: {
      name: channel,
      provider_type: 'webhook',
      credentials: { url: receiver.url },
    },
  });
  expect(created.ok()).toBe(true);

  await page.goto(`/projects/${project.id}/alerts/new?type=new_issue`);
  await page.getByRole('textbox', { name: 'Name', exact: true }).fill(alert);
  await page.getByRole('radio', { name: 'Every time' }).click();
  await page.getByText(channel).click();
  await page.getByRole('button', { name: 'Create alert' }).click();
  await expect(page.getByRole('heading', { level: 1 })).toHaveText(alert);

  await sendError(request, project.dsn, {
    type: 'PagerWorthy',
    value: 'database unreachable',
  });

  await expect
    .poll(() => receiver.bodies.join('\n'), { timeout: 20_000 })
    .toContain('PagerWorthy');
  receiver.close();
});

// "It is fixed" matters as much as "it broke". The server's alert worker
// sends it, so nothing but a running server shows it is wired up.
test('resolving an issue posts to the webhook of a resolved alert', async ({
  page,
  request,
}) => {
  test.setTimeout(90_000);
  const receiver = await webhookReceiver();
  const project = await createProject(request);
  const channel = unique('fixed-hook');
  const created = await request.post('/api/integrations', {
    data: {
      name: channel,
      provider_type: 'webhook',
      credentials: { url: receiver.url },
    },
  });
  expect(created.ok()).toBe(true);
  const { id: integration_id } = await created.json();
  const rule = await request.post(`/api/projects/${project.id}/alert-rules`, {
    data: {
      name: 'Fixed',
      alert_types: ['resolved'],
      channels: [{ integration_id, routing_override: {} }],
    },
  });
  expect(rule.ok()).toBe(true);

  await sendError(request, project.dsn, {
    type: 'SoonFixed',
    value: 'not for long',
  });
  await page.goto(`/projects/${project.id}/issues`);
  await page
    .getByRole('link', { name: /SoonFixed/ })
    .first()
    .click();
  await page.getByRole('button', { name: 'Resolve', exact: true }).click();

  await expect
    .poll(() => receiver.bodies.join('\n'), { timeout: 45_000 })
    .toContain('"alert_type":"resolved"');
  expect(receiver.bodies.join('\n')).toContain('SoonFixed');
  receiver.close();
});

// An outage alert is found from the monitor, not by knowing that an outage
// is an issue: the link there carries the filter, and the triggers for down,
// down again and back up, into the saved rule.
test('an alert made from an uptime monitor follows its outages only', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  const channel = unique('uptime-hook');
  const alert = unique('Outages');
  const created = await request.post('/api/integrations', {
    data: {
      name: channel,
      provider_type: 'webhook',
      credentials: { url: 'http://127.0.0.1:9/unused' },
    },
  });
  expect(created.ok()).toBe(true);
  const monitor = await request.post(`/api/projects/${project.id}/uptime`, {
    data: {
      name: 'Health',
      config: {
        url: 'http://127.0.0.1:9/health',
        interval_seconds: 3600,
        timeout_ms: 2000,
      },
    },
  });
  expect(monitor.ok()).toBe(true);
  const { id } = await monitor.json();

  await page.goto(`/projects/${project.id}/uptime/m/${id}`);
  await page.getByRole('link', { name: 'New alert' }).click();
  await page.getByRole('textbox', { name: 'Name', exact: true }).fill(alert);
  await page.getByText(channel).click();
  await page.getByRole('button', { name: 'Create alert' }).click();
  await expect(page.getByRole('heading', { level: 1 })).toHaveText(alert);

  const rules = await request.get(`/api/projects/${project.id}/alert-rules`);
  expect(await rules.json()).toMatchObject([
    {
      alert_types: ['new_issue', 'regression', 'resolved'],
      conditions: {
        issue_type: { include: true, value: 'uptime_domain_failure' },
      },
    },
  ]);
});

// The minimum of events holds back new issues only: read as a limit on the
// whole alert, a recovery would seem to wait for ten events too.
test('an alert with several triggers says its minimum is for new issues', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  const rule = await request.post(`/api/projects/${project.id}/alert-rules`, {
    data: {
      name: 'Noisy or fixed',
      alert_types: ['new_issue', 'resolved'],
      conditions: { min_events: 10 },
    },
  });
  expect(rule.ok()).toBe(true);
  const { id } = await rule.json();

  await page.goto(`/projects/${project.id}/alerts`);
  await expect(page.getByText('new issues after 10 events')).toBeVisible();
  await page.goto(`/projects/${project.id}/alerts/${id}`);
  await expect(
    page.getByText('new issues only once they reach 10 events'),
  ).toBeVisible();
});

// A metric monitor has its own form, so an address that lists it among
// triggers opens the alert form with the triggers alone, ready to save.
test('an address mixing a metric monitor with triggers keeps the triggers', async ({
  page,
  request,
}) => {
  const project = await createProject(request);
  const channel = unique('mixed-hook');
  const alert = unique('Mixed');
  const created = await request.post('/api/integrations', {
    data: {
      name: channel,
      provider_type: 'webhook',
      credentials: { url: 'http://127.0.0.1:9/unused' },
    },
  });
  expect(created.ok()).toBe(true);

  await page.goto(
    `/projects/${project.id}/alerts/new?type=metric_monitor,resolved`,
  );
  await page.getByRole('textbox', { name: 'Name', exact: true }).fill(alert);
  await page.getByText(channel).click();
  await page.getByRole('button', { name: 'Create alert' }).click();
  await expect(page.getByRole('heading', { level: 1 })).toHaveText(alert);

  const rules = await request.get(`/api/projects/${project.id}/alert-rules`);
  expect(await rules.json()).toMatchObject([{ alert_types: ['resolved'] }]);
});

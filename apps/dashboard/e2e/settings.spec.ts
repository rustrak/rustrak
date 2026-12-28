import {
  createMember,
  createProject,
  expect,
  freshContext,
  newPage,
  sendError,
  test,
  unique,
} from './support';

test.describe('project settings', () => {
  test('a renamed project is listed by its new name', async ({
    page,
    request,
  }) => {
    const project = await createProject(request);
    const name = unique('renamed');

    await page.goto(`/projects/${project.id}/settings/general`);
    const field = page.getByRole('textbox', { name: 'Name' });
    await field.fill(name);
    await field.press('Enter');
    await expect(
      page.getByRole('navigation', { name: 'Breadcrumb' }),
    ).toContainText(name);

    await page.goto('/projects');
    const list = page.getByRole('main');
    await expect(list.getByRole('link', { name, exact: true })).toBeVisible();
    await expect(
      list.getByRole('link', { name: project.name, exact: true }),
    ).toHaveCount(0);
  });

  test('a deleted project is gone and its DSN stops accepting events', async ({
    page,
    request,
  }) => {
    const project = await createProject(request);
    await sendError(request, project.dsn, { type: 'Before', value: 'removal' });

    await page.goto(`/projects/${project.id}/settings/general`);
    await page.getByRole('button', { name: 'Remove Project' }).click();
    await page
      .getByRole('alertdialog', { name: `Delete "${project.name}"?` })
      .getByRole('button', { name: 'Delete' })
      .click();

    await expect(page).toHaveURL(/\/projects$/);
    await expect(
      page.getByRole('main').getByRole('link', { name: project.name }),
    ).toHaveCount(0);
    const { username: key } = new URL(project.dsn);
    const ingest = await request.post(`/api/${project.id}/store/`, {
      headers: {
        'X-Sentry-Auth': `Sentry sentry_version=7, sentry_key=${key}`,
      },
      data: { message: 'after removal' },
    });
    expect(ingest.ok()).toBe(false);
  });

  test('a project told not to store IP addresses keeps that choice', async ({
    page,
    request,
  }) => {
    const project = await createProject(request);
    const name = 'Prevent storing IP addresses';

    await page.goto(`/projects/${project.id}/settings/data`);
    const toggle = page.getByRole('switch', { name });
    await expect(toggle).not.toBeChecked();
    await toggle.click();
    await expect(
      page.getByText('IP addresses are no longer stored'),
    ).toBeVisible();

    await page.reload();
    await expect(page.getByRole('switch', { name })).toBeChecked();
  });

  test('a scrubbing rule made from an event scrubs the events after it', async ({
    page,
    request,
  }) => {
    const project = await createProject(request);
    const seen = await sendError(request, project.dsn, {
      type: 'OrderError',
      value: 'order ORD-4821 failed',
    });

    await page.goto(`/projects/${project.id}/settings/data`);
    await page.getByRole('button', { name: 'Add rule' }).click();
    const dialog = page.getByRole('dialog', { name: 'Add scrubbing rule' });
    await dialog.getByRole('combobox', { name: 'Method' }).click();
    await page.getByRole('option', { name: 'Replace' }).click();
    await expect(page.getByRole('listbox')).toBeHidden();
    await dialog.getByRole('textbox', { name: 'Placeholder' }).fill('[order]');
    await dialog.getByRole('combobox', { name: 'Data type' }).click();
    await page.getByRole('option', { name: 'Regex matches' }).click();
    await expect(page.getByRole('listbox')).toBeHidden();
    await dialog.getByRole('textbox', { name: 'Regex' }).fill('ORD-\\d+');

    // The source is picked from what the event held, as Sentry offers it.
    const eventId = dialog.getByRole('textbox', { name: 'Event ID' });
    await eventId.fill(seen.eventId);
    await eventId.press('Enter');
    await expect(
      dialog.getByLabel('Suggestions from this event'),
    ).toBeVisible();
    await dialog.getByRole('combobox', { name: 'Source' }).fill('$error.v');
    await page.getByRole('option', { name: /\$error\.value/ }).click();
    await expect(dialog.getByRole('combobox', { name: 'Source' })).toHaveValue(
      '$error.value',
    );
    await dialog.getByRole('button', { name: 'Save rule' }).click();
    await expect(dialog).toBeHidden();

    await page.reload();
    await expect(
      page.getByText('[Replace] [ORD-\\d+] with [order]'),
    ).toBeVisible();
    await expect(page.getByText('from $error.value')).toBeVisible();

    const next = await sendError(request, project.dsn, {
      type: 'OrderError',
      value: 'order ORD-77 failed',
    });
    const stored = await request.get(
      `/api/projects/${project.id}/events/sentry/${next.eventId}`,
    );
    const body = JSON.stringify(await stored.json());
    expect(body).toContain('order [order] failed');
    expect(body).not.toContain('ORD-77');
  });

  test('what was scrubbed is marked on the event, with the rule that did it', async ({
    page,
    request,
  }) => {
    const project = await createProject(request);
    const { issueId } = await sendError(request, project.dsn, {
      type: 'LoginError',
      value: 'login failed',
      extra: {
        password: 'hunter2',
        a_password_number: 42,
        plan: 'pro',
        nested: { creds: { password: 'x' } },
      },
      // Headers as pairs, as Relay stores them.
      request: {
        method: 'GET',
        url: 'https://api.example.com/',
        headers: [['Authorization', 'Bearer abc']],
      },
    });

    await page.goto(`/projects/${project.id}/issues/${issueId}`);
    const details = page.locator('#details');
    // The value, the header and the one nested in a tree, each marked.
    const filtered = details.getByText('[Filtered]', { exact: true });
    await expect(filtered).toHaveCount(3);
    for (const each of await filtered.all()) {
      await expect(each).toHaveClass(/bg-danger-surface/);
    }
    // A header row of its own, named by the header, not a tree of the pair.
    await expect(
      details.getByText('Authorization', { exact: true }),
    ).toBeVisible();
    await filtered.first().hover();
    await expect(
      page.getByText(
        'Replaced by a data scrubbing rule in the project settings',
      ),
    ).toBeVisible();
    // A value taken out reads as one, not as the `null` it became.
    await expect(details.getByText('<redacted>')).toBeVisible();
    await expect(details.getByText('pro', { exact: true })).not.toHaveClass(
      /bg-danger-surface/,
    );
  });

  test("a request's body and cookies are shown, with what was scrubbed in them marked", async ({
    page,
    request,
  }) => {
    const project = await createProject(request);
    const { issueId } = await sendError(request, project.dsn, {
      type: 'PaymentDeclined',
      value: 'card declined',
      request: {
        method: 'POST',
        url: 'https://api.example.com/payments',
        data: { card_number: '4242 4242 4242 4242', plan: 'pro' },
        cookies: { sessionid: 'abc123', theme: 'dark' },
      },
    });

    await page.goto(`/projects/${project.id}/issues/${issueId}`);
    const details = page.locator('#details');
    await expect(details.getByText('Body', { exact: true })).toBeVisible();
    await expect(details.getByText('Cookies', { exact: true })).toBeVisible();
    const filtered = details.getByText('[Filtered]', { exact: true });
    // The card in the body and the session cookie.
    await expect(filtered).toHaveCount(2);
    for (const each of await filtered.all()) {
      await expect(each).toHaveClass(/bg-danger-surface/);
    }
    // A JSON body is a tree, as Sentry shows it; cookies are rows.
    await expect(
      details.getByText('card_number', { exact: true }),
    ).toBeVisible();
    await expect(details.getByText('"pro"', { exact: true })).toBeVisible();
    await expect(details.getByText('dark', { exact: true })).toBeVisible();
    await expect(details.getByText('dark', { exact: true })).not.toHaveClass(
      /bg-danger-surface/,
    );
  });

  test('a form body, the query string and the Cookie header are read into rows', async ({
    page,
    request,
  }) => {
    const project = await createProject(request);
    const { issueId } = await sendError(request, project.dsn, {
      type: 'PaymentDeclined',
      value: 'card declined',
      request: {
        method: 'post',
        url: 'https://api.example.com/payments?token=abc&step=review',
        data: 'card_number=4242+4242+4242+4242&plan=pro',
        headers: [['Cookie', 'sessionid=abc123; theme=dark']],
      },
    });

    await page.goto(`/projects/${project.id}/issues/${issueId}`);
    const details = page.locator('#details');
    // The token, the card and the session cookie, each in a row of its own.
    const filtered = details.getByText('[Filtered]', { exact: true });
    await expect(filtered).toHaveCount(3);
    for (const name of ['token', 'card_number', 'sessionid', 'step']) {
      await expect(details.getByText(name, { exact: true })).toBeVisible();
    }
    await expect(details.getByText('review', { exact: true })).toBeVisible();
    await expect(details.getByText('pro', { exact: true })).toBeVisible();
    await expect(
      details.getByText('https://api.example.com/payments', { exact: true }),
    ).toBeVisible();
    await expect(details.getByText('Cookie', { exact: true })).toHaveCount(0);
  });

  test('a request the rows cannot hold is still shown', async ({
    page,
    request,
  }) => {
    const project = await createProject(request);
    const set = await request.patch(`/api/projects/${project.id}`, {
      data: {
        relay_pii_config: JSON.stringify({
          rules: {},
          applications: { 'request.cookies': ['@anything:remove'] },
        }),
      },
    });
    expect(set.ok()).toBe(true);
    const { issueId } = await sendError(request, project.dsn, {
      type: 'FormError',
      value: 'bad form',
      request: {
        // Only a query string and a fragment once the URL is read.
        url: '?step=2#pay',
        // Not a form once parsed, whatever its header says.
        data: 'flag=',
        headers: [['Content-Type', 'application/x-www-form-urlencoded']],
        cookies: { sessionid: 'abc123' },
      },
    });

    await page.goto(`/projects/${project.id}/issues/${issueId}`);
    const details = page.locator('#details');
    await expect(details.getByText('Request', { exact: true })).toBeVisible();
    await expect(details.getByText('step', { exact: true })).toBeVisible();
    await expect(details.getByText('pay', { exact: true })).toBeVisible();
    await expect(details.getByText('flag=', { exact: true })).toBeVisible();
    // Cookies taken out whole read as taken out, not as nothing.
    await expect(details.getByText('Cookies', { exact: true })).toBeVisible();
    await expect(details.getByText('<redacted>')).toBeVisible();

    // A request with nothing else is still a Request section.
    const only = await sendError(request, project.dsn, {
      type: 'QueryError',
      value: 'bad query',
      request: { url: '?page=3&draft=' },
    });
    await page.goto(`/projects/${project.id}/issues/${only.issueId}`);
    await expect(
      page.locator('#details').getByText('page', { exact: true }),
    ).toBeVisible();
    // A parameter sent empty is still one.
    await expect(
      page.locator('#details').getByText('draft', { exact: true }),
    ).toBeVisible();
  });

  test('what was scrubbed in the trace, the trail, the tags and the user is marked too', async ({
    page,
    request,
  }) => {
    const project = await createProject(request);
    const set = await request.patch(`/api/projects/${project.id}`, {
      data: {
        scrub_ip_addresses: true,
        relay_pii_config: JSON.stringify({
          rules: {},
          applications: {
            'tags.secret': ['@anything:remove'],
            // The defaults leave an exception's message alone, as Relay's do.
            '$error.value': ['@creditcard:filter'],
            // A URL is only scrubbed when a selector names it, as in Relay.
            'request.url': ['@urlauth:legacy'],
          },
        }),
      },
    });
    expect(set.ok()).toBe(true);
    const { issueId } = await sendError(request, project.dsn, {
      type: 'LoginError',
      value: 'declined card 4242424242424242',
      vars: { password: 'pw', attempts: 3 },
      request: { url: 'https://jane:hunter2@api.example.com/login' },
      more: {
        logentry: { formatted: 'charged 4242424242424242' },
        breadcrumbs: {
          values: [{ category: 'auth', message: 'paid with 4242424242424242' }],
        },
        tags: { secret: 'shh', team: 'core' },
        user: { id: '42', ip_address: '198.51.100.1' },
      },
    });

    await page.goto(`/projects/${project.id}/issues/${issueId}`);
    const marked = async (section: string, text: string) => {
      const found = page
        .locator(`#${section}`)
        .getByText(text, { exact: true });
      await expect(found.first()).toBeVisible();
      // The tint is on the span around the text (`<redacted>` is in an `<i>`).
      for (const each of await found.all()) {
        await expect(
          each.locator('xpath=ancestor-or-self::span[1]'),
        ).toHaveClass(/bg-danger-surface/);
      }
    };
    // The exception's value and a variable of the frame.
    await expect(
      page.locator('#stacktrace').getByText('[Filtered]', { exact: true }),
    ).toHaveCount(2);
    await marked('stacktrace', '[Filtered]');
    await marked('breadcrumbs', '[Filtered]');
    await marked('details', '[creditcard]'); // the log entry
    await marked('tags', '<redacted>');
    await marked('highlights', '[Filtered]'); // the password in the URL
    await marked('context', '<redacted>'); // the user's address
    await expect(
      page.locator('#tags').getByText('core', { exact: true }),
    ).not.toHaveClass(/bg-danger-surface/);
  });

  test('scrubbed values read right in colored text, taken out or kept as the SDK sent them', async ({
    page,
    request,
  }) => {
    const project = await createProject(request);
    const set = await request.patch(`/api/projects/${project.id}`, {
      data: {
        relay_pii_config: JSON.stringify({
          rules: {
            gone: {
              type: 'pattern',
              pattern: '^gone$',
              redaction: { method: 'remove' },
            },
          },
          applications: {
            '$error.value': ['@creditcard:filter'],
            'request.url': ['@anything:remove'],
            '$logentry.formatted': ['gone'],
          },
        }),
      },
    });
    expect(set.ok()).toBe(true);
    const tinted = (found: ReturnType<typeof page.getByText>) =>
      expect(found.locator('xpath=ancestor-or-self::span[1]')).toHaveClass(
        /bg-danger-surface/,
      );

    // Colored text, an address taken out, a null the SDK annotated itself.
    const colored = await sendError(request, project.dsn, {
      type: 'PayError',
      value: '\u001b[31mdeclined 4242424242424242\u001b[0m',
      request: { url: 'https://api.example.com/pay' },
      more: {
        logentry: { formatted: '\u001b[1mcharged 4242424242424242\u001b[0m' },
        extra: { note: null },
        _meta: { extra: { note: { '': { err: ['invalid_data'] } } } },
      },
    });
    await page.goto(`/projects/${project.id}/issues/${colored.issueId}`);
    const trace = page.locator('#stacktrace');
    await tinted(trace.getByText('[Filtered]', { exact: true }));
    await expect(trace.getByText('[31m')).toHaveCount(0);
    const details = page.locator('#details');
    await tinted(details.getByText('[creditcard]', { exact: true }));
    await expect(details.getByText('[1m')).toHaveCount(0);
    await tinted(page.locator('#highlights').getByText('<redacted>'));
    await tinted(details.getByText('<redacted>')); // the request's URL
    await expect(details.getByText('null', { exact: true })).toBeVisible();

    // A URL taken out with a tag to fall back on; a message taken out whole.
    const fallback = await sendError(request, project.dsn, {
      type: 'TagError',
      value: 'plain',
      request: { url: 'https://api.example.com/pay' },
      more: {
        tags: { url: 'https://tag.example.com/' },
        logentry: { formatted: 'gone' },
      },
    });
    await page.goto(`/projects/${project.id}/issues/${fallback.issueId}`);
    const url = page
      .locator('#highlights')
      .getByText('https://tag.example.com/', { exact: true });
    await expect(url).toBeVisible();
    await expect(
      page
        .locator('#highlights dd')
        .filter({ hasText: 'https://tag.example.com/' })
        .locator('.bg-danger-surface'),
    ).toHaveCount(0);
    const formatted = page
      .locator('#details div')
      .filter({ has: page.getByText('Formatted', { exact: true }) })
      .last();
    await tinted(formatted.getByText('<redacted>'));
  });

  test('a member sees a project only once added to it', async ({
    page,
    browser,
    request,
  }) => {
    const project = await createProject(request);
    const member = await createMember(request, browser);
    const role = unique('Viewer');
    const created = await request.post('/api/roles', {
      data: {
        name: role,
        permissions: [{ resource: 'issues', action: 'read' }],
      },
    });
    expect(created.ok()).toBe(true);

    await member.page.goto(`/projects/${project.id}/issues`);
    await expect(member.page.getByRole('heading', { level: 1 })).toHaveText(
      'Page not found',
    );

    await page.goto(`/projects/${project.id}/settings/members`);
    await page.getByRole('button', { name: 'Add Member' }).click();
    const dialog = page.getByRole('dialog', { name: 'Add Member' });
    await dialog
      .getByRole('combobox', { name: 'Select a user to add' })
      .click();
    await page.getByRole('option', { name: new RegExp(member.email) }).click();
    await expect(page.getByRole('listbox')).toBeHidden();
    await dialog.getByRole('combobox', { name: 'Role for new member' }).click();
    await page.getByRole('option', { name: role }).click();
    await expect(page.getByRole('listbox')).toBeHidden();
    await dialog.getByRole('button', { name: 'Add' }).click();
    await expect(dialog).toBeHidden();

    await member.page.reload();
    await expect(member.page.getByRole('heading', { level: 1 })).toHaveText(
      'Issues',
    );
  });
});

test.describe('your account', () => {
  test('an API token authenticates until it is revoked', async ({
    page,
    playwright,
  }) => {
    const name = unique('ci-token');
    await page.goto('/settings/tokens');
    await page.getByRole('button', { name: 'New Token' }).click();
    await page
      .getByRole('dialog', { name: 'Create API Token' })
      .getByRole('textbox', { name: 'Description (optional)' })
      .fill(name);
    await page.getByRole('button', { name: 'Create Token' }).click();

    // Shown once, for the user to copy.
    const created = page.getByRole('dialog', { name: 'Token Created' });
    const token = (await created.getByRole('code').textContent()) ?? '';
    await created.getByRole('button', { name: 'Done' }).click();

    const api = await playwright.request.newContext({
      baseURL: test.info().project.use.baseURL,
      storageState: { cookies: [], origins: [] },
      extraHTTPHeaders: { Authorization: `Bearer ${token}` },
    });
    expect((await api.get('/api/projects')).status()).toBe(200);

    // A token row has no landmark of its own: the smallest block holding its
    // description and an "Actions" button is the row.
    const row = page
      .getByRole('main')
      .locator('div')
      .filter({
        hasText: name,
        has: page.getByRole('button', { name: 'Actions' }),
      })
      .last();
    await row.getByRole('button', { name: 'Actions' }).click();
    await page.getByRole('menuitem', { name: `Delete token ${name}` }).click();
    await page
      .getByRole('alertdialog', { name: 'Delete Token?' })
      .getByRole('button', { name: 'Delete' })
      .click();
    await expect(page.getByRole('alertdialog')).toBeHidden();

    await expect(page.getByText(name)).toHaveCount(0);
    expect((await api.get('/api/projects')).status()).toBe(401);
    await api.dispose();
  });

  test('a changed password replaces the old one', async ({
    browser,
    request,
  }) => {
    const member = await createMember(request, browser);
    const newPassword = 'a-new-password-42';

    await member.page.goto('/settings/profile');
    await member.page.getByRole('button', { name: 'Change password' }).click();
    const dialog = member.page.getByRole('dialog', { name: 'Change password' });
    await dialog
      .getByRole('textbox', { name: 'Current password' })
      .fill(member.password);
    await dialog
      .getByRole('textbox', { name: 'New password', exact: true })
      .fill(newPassword);
    await dialog
      .getByRole('textbox', { name: 'Confirm new password' })
      .fill(newPassword);
    await dialog.getByRole('button', { name: 'Change password' }).click();
    await expect(dialog).toBeHidden();

    // A context of its own, so signing in here leaves the admin's alone.
    const anonymous = await freshContext(browser);
    const login = (password: string) =>
      anonymous.request.post('/auth/login', {
        data: { email: member.email, password },
      });
    expect((await login(member.password)).status()).toBe(401);
    expect((await login(newPassword)).ok()).toBe(true);
    await anonymous.close();
  });

  test('the chosen language is kept on the account', async ({
    browser,
    request,
  }) => {
    // Its own user: the language is saved on the account, not the browser.
    const member = await createMember(request, browser);
    await member.page.goto('/settings/preferences');
    await member.page.getByRole('combobox', { name: 'Language' }).click();
    await member.page.getByRole('option', { name: 'Español' }).click();
    await expect(member.page.getByRole('heading', { level: 1 })).toHaveText(
      'Preferencias',
    );

    // Another browser, signed in fresh: nothing local carries the choice.
    const elsewhere = await freshContext(browser);
    await elsewhere.request.post('/auth/login', {
      data: { email: member.email, password: member.password },
    });
    const page = await newPage(elsewhere);
    await page.goto('/settings/profile');
    await expect(page.getByRole('heading', { level: 1 })).toHaveText('Perfil');
  });
});

import { createProject, expect, sendError, test, unique } from './support';

test.describe('issues', () => {
  test('an issue shows the exception and where it was thrown', async ({
    page,
    request,
  }) => {
    const project = await createProject(request);
    await sendError(request, project.dsn, {
      type: 'KeyError',
      value: "'user_id'",
      fn: 'load_profile',
    });

    await page.goto(`/projects/${project.id}/issues`);
    await page.getByRole('link', { name: "KeyError: 'user_id'" }).click();

    await expect(page.getByRole('heading', { level: 1 })).toHaveText(
      'KeyError',
    );
    const stack = page.getByRole('group').filter({
      has: page.getByRole('heading', { name: 'Stack Trace' }),
    });
    await expect(stack.getByText("'user_id'")).toBeVisible();
    await expect(
      stack.getByRole('button', { name: /load_profile app\.py:42/ }),
    ).toBeVisible();
  });

  test('resolving an issue moves it from Open to Resolved', async ({
    page,
    request,
  }) => {
    const project = await createProject(request);
    const title = 'TimeoutError: upstream took 30s';
    const { issueId } = await sendError(request, project.dsn, {
      type: 'TimeoutError',
      value: 'upstream took 30s',
    });

    await page.goto(`/projects/${project.id}/issues/${issueId}`);
    await page.getByRole('button', { name: 'Resolve', exact: true }).click();
    await expect(
      page.getByRole('button', { name: /^Unresolve/ }),
    ).toBeVisible();

    // From the server, not the cache the click just wrote.
    await page.goto(`/projects/${project.id}/issues`);
    await expect(page.getByText('No issues found')).toBeVisible();
    await expect(page.getByRole('link', { name: title })).toBeHidden();

    await page.getByRole('tab', { name: 'Resolved' }).click();
    await expect(page.getByRole('link', { name: title })).toBeVisible();
  });

  test('a search narrows the list and survives a reload', async ({
    page,
    request,
  }) => {
    const project = await createProject(request);
    const wanted = unique('Wanted');
    await sendError(request, project.dsn, { type: wanted, value: 'match me' });
    await sendError(request, project.dsn, {
      type: 'OtherError',
      value: 'noise',
    });

    await page.goto(`/projects/${project.id}/issues`);
    await expect(
      page.getByRole('link', { name: 'OtherError: noise' }),
    ).toBeVisible();

    const search = page.getByRole('combobox', { name: /Filter by/ });
    await search.fill(wanted);
    await search.press('Enter');

    for (const _ of ['before reload', 'after reload']) {
      await expect(page).toHaveURL(new RegExp(`[?&]q=${wanted}`));
      await expect(
        page.getByRole('link', { name: `${wanted}: match me` }),
      ).toBeVisible();
      await expect(
        page.getByRole('link', { name: 'OtherError: noise' }),
      ).toBeHidden();
      await page.reload();
    }
  });

  test('the list opens on the sort last picked (#605)', async ({
    page,
    request,
  }) => {
    const project = await createProject(request);
    const busy = unique('Busy');
    for (const _ of [1, 2, 3]) {
      await sendError(request, project.dsn, { type: busy, value: 'often' });
    }
    // Seen last, so first by the default sort.
    await sendError(request, project.dsn, { type: 'Rare', value: 'once' });
    const firstRow = page.getByRole('row').nth(1);

    await page.goto(`/projects/${project.id}/issues`);
    await expect(firstRow).toContainText('Rare: once');
    await page.getByRole('button', { name: 'Events' }).click();
    await page.getByRole('button', { name: 'Most events' }).click();
    await expect(firstRow).toContainText(`${busy}: often`);

    // Away and back through the sidebar, in the same tab.
    const nav = page.getByRole('navigation', { name: 'Main navigation' });
    await nav.getByRole('link', { name: 'Overview' }).click();
    await nav.getByRole('link', { name: 'Issues' }).click();
    await expect(page).toHaveURL(/\/issues$/);
    await expect(firstRow).toContainText(`${busy}: often`);

    // Clearing the sort it opened on shows the default order at once, and
    // the list opens on that after a reload too.
    await page.getByRole('button', { name: 'Events' }).click();
    await page.getByRole('button', { name: 'Most events' }).click();
    await expect(firstRow).toContainText('Rare: once');
    await page.reload();
    await expect(firstRow).toContainText('Rare: once');
  });

  test('the all-projects list shows issues from every project', async ({
    page,
    request,
  }) => {
    const marker = unique('cross');
    const first = await createProject(request);
    const second = await createProject(request);
    await sendError(request, first.dsn, { type: 'FirstError', value: marker });
    await sendError(request, second.dsn, {
      type: 'SecondError',
      value: marker,
    });

    await page.goto(`/issues?q=${marker}`);
    const rows = page.getByRole('row');
    await expect(
      rows.filter({ hasText: `FirstError: ${marker}` }),
    ).toContainText(first.name);
    await expect(
      rows.filter({ hasText: `SecondError: ${marker}` }),
    ).toContainText(second.name);
  });

  test('the all-projects list also shows the resolved issues of every project', async ({
    page,
    request,
  }) => {
    const marker = unique('done');
    const projects = [
      await createProject(request),
      await createProject(request),
    ];
    for (const { id, dsn } of projects) {
      const { issueId } = await sendError(request, dsn, {
        type: 'ResolvedError',
        value: marker,
      });
      const resolved = await request.patch(
        `/api/projects/${id}/issues/${issueId}`,
        { data: { status: 'resolved' } },
      );
      expect(resolved.ok()).toBe(true);
    }

    await page.goto(`/issues?q=${marker}`);
    const rows = page
      .getByRole('row')
      .filter({ hasText: `ResolvedError: ${marker}` });
    await expect(page.getByText('No issues found')).toBeVisible();
    await expect(rows).toHaveCount(0);

    await page.getByRole('radio', { name: 'Resolved' }).click();
    await expect(rows).toHaveCount(projects.length);
    // The search stays: only the state changes. Read from the address, since
    // the rows would be there without it too.
    await expect(page).toHaveURL((url) => url.searchParams.get('q') === marker);
    for (const { name } of projects) {
      await expect(rows.filter({ hasText: name })).toHaveCount(1);
    }
  });

  test('resolving the selected issues leaves the rest open', async ({
    page,
    request,
  }) => {
    const project = await createProject(request);
    for (const type of ['FirstBulk', 'SecondBulk', 'KeptOpen']) {
      await sendError(request, project.dsn, { type, value: 'bulk' });
    }

    await page.goto(`/projects/${project.id}/issues`);
    for (const type of ['FirstBulk', 'SecondBulk']) {
      await page
        .getByRole('row')
        .filter({ hasText: `${type}: bulk` })
        .getByRole('checkbox', { name: 'Select row' })
        .check();
    }
    await page
      .getByRole('toolbar', { name: 'Actions for the selected rows' })
      .getByRole('button', { name: 'Resolve' })
      .click();
    // Gone from Open on screen, then from the server after a reload.
    await expect(
      page.getByRole('link', { name: 'FirstBulk: bulk' }),
    ).toBeHidden();

    await page.reload();
    await expect(
      page.getByRole('link', { name: 'KeptOpen: bulk' }),
    ).toBeVisible();
    await expect(
      page.getByRole('link', { name: 'FirstBulk: bulk' }),
    ).toBeHidden();
    await expect(
      page.getByRole('link', { name: 'SecondBulk: bulk' }),
    ).toBeHidden();

    await page.getByRole('tab', { name: 'Resolved' }).click();
    await expect(
      page.getByRole('link', { name: 'FirstBulk: bulk' }),
    ).toBeVisible();
    await expect(
      page.getByRole('link', { name: 'SecondBulk: bulk' }),
    ).toBeVisible();
  });

  test('a deleted issue is gone, not just hidden', async ({
    page,
    request,
  }) => {
    const project = await createProject(request);
    const { issueId } = await sendError(request, project.dsn, {
      type: 'DeleteMe',
      value: 'once',
    });

    await page.goto(`/projects/${project.id}/issues/${issueId}`);
    await page.getByRole('button', { name: 'Issue actions' }).click();
    await page.getByRole('menuitem', { name: 'Delete issue' }).click();
    await expect(page.getByRole('menu')).toBeHidden();
    await page
      .getByRole('alertdialog')
      .getByRole('button', { name: 'Delete' })
      .click();

    await expect(page).toHaveURL(new RegExp(`/projects/${project.id}/issues$`));
    await page.getByRole('tab', { name: 'All' }).click();
    await expect(
      page.getByRole('link', { name: 'DeleteMe: once' }),
    ).toBeHidden();
    const gone = await request.get(
      `/api/projects/${project.id}/issues/${issueId}`,
    );
    expect(gone.status()).toBe(404);
  });

  test('assigning an issue to yourself shows you as its assignee', async ({
    page,
    request,
  }) => {
    const project = await createProject(request);
    const { issueId } = await sendError(request, project.dsn, {
      type: 'Unowned',
      value: 'needs someone',
    });

    await page.goto(`/projects/${project.id}/issues/${issueId}`);
    await page.getByRole('button', { name: 'Unassigned' }).click();
    await page.getByRole('menuitem', { name: 'Assign to me' }).click();
    await expect(page.getByRole('button', { name: 'Unassigned' })).toBeHidden();

    await page.goto(`/projects/${project.id}/issues`);
    const row = page
      .getByRole('row')
      .filter({ hasText: 'Unowned: needs someone' });
    await expect(
      row.getByRole('cell', { name: 'Me', exact: true }),
    ).toBeVisible();
  });

  test('an issue only offers to connect a repository while the project has none', async ({
    page,
    request,
  }) => {
    const project = await createProject(request);
    const { issueId } = await sendError(request, project.dsn, {
      type: 'KeyError',
      value: "'user_id'",
    });
    const offer = (name: string) =>
      page.getByRole('link', { name: `Connect this project to ${name}` });

    await page.goto(`/projects/${project.id}/issues/${issueId}`);
    await expect(offer('GitHub')).toBeVisible();
    await expect(offer('GitLab')).toBeVisible();
    await expect(offer('Gitea')).toBeVisible();

    // Every read answered and drawn: until then no offer shows either way.
    const github = `**/api/projects/${project.id}/github`;
    const gitlab = `**/api/projects/${project.id}/gitlab`;
    const gitea = `**/api/projects/${project.id}/gitea`;
    const reloadAndSettle = async () => {
      const reads = [github, gitlab, gitea].map((url) =>
        page.waitForResponse(url),
      );
      await page.reload();
      for (const read of await Promise.all(reads)) await read.finished();
      await expect(page.getByText('Activity', { exact: true })).toBeVisible();
      await page.waitForLoadState('networkidle');
    };

    // A read that fails does not say the project has no repository.
    await page.route(gitlab, (route) =>
      route.fulfill({ status: 403, json: { error: 'Forbidden' } }),
    );
    await reloadAndSettle();
    await expect(offer('GitHub')).toBeHidden();
    await expect(offer('GitLab')).toBeHidden();
    await expect(offer('Gitea')).toBeHidden();
    await page.unroute(gitlab);

    await page.route(github, (route) =>
      route.fulfill({
        json: {
          project_id: project.id,
          installation_id: 1,
          repo_full_name: 'acme/web',
          html_url: 'https://github.com/acme/web',
          default_branch: 'main',
          code_mappings: [],
          auto_create_issues: false,
          auto_create_conditions: {},
          issue_template: { labels: [], title_prefix: '', body_footer: '' },
          codeowners_synced_at: null,
          codeowners_rules: null,
        },
      }),
    );
    await reloadAndSettle();
    await expect(offer('GitHub')).toBeHidden();
    await expect(offer('GitLab')).toBeHidden();
    await expect(offer('Gitea')).toBeHidden();
  });

  test('a comment is kept in the issue activity', async ({ page, request }) => {
    const project = await createProject(request);
    const { issueId } = await sendError(request, project.dsn, {
      type: 'Discussed',
      value: 'needs context',
    });
    const comment = unique('Rolled back the deploy');

    await page.goto(`/projects/${project.id}/issues/${issueId}`);
    await page
      .getByRole('textbox', { name: 'Leave a comment...' })
      .fill(comment);
    await page.getByRole('button', { name: 'Comment' }).click();
    const activity = page.getByRole('complementary', { name: 'Details' });
    await expect(activity.getByText(comment)).toBeVisible();

    await page.reload();
    await expect(activity.getByText(comment)).toBeVisible();
  });

  test('every event of an issue can be read, not only the latest', async ({
    page,
    request,
  }) => {
    const project = await createProject(request);
    const error = { type: 'Recurring', value: 'twice' };
    const { issueId } = await sendError(request, project.dsn, {
      ...error,
      user: 'first-user',
    });
    await sendError(request, project.dsn, { ...error, user: 'second-user' });

    await page.goto(`/projects/${project.id}/issues/${issueId}`);
    await expect(page.getByText('Event 2 of 2')).toBeVisible();
    await expect(page.getByText('second-user').first()).toBeVisible();

    await page.getByRole('button', { name: 'Previous event' }).click();
    await expect(page.getByText('Event 1 of 2')).toBeVisible();
    await expect(page.getByText('first-user').first()).toBeVisible();
    await expect(page.getByText('second-user')).toHaveCount(0);
  });
  test('resolved in the current release, only that release or a later one reopens it', async ({
    page,
    request,
  }) => {
    const project = await createProject(request);
    const error = { type: 'TenantError', value: unique('staggered') };
    await sendError(request, project.dsn, { ...error, release: 'app@1.0.0' });
    const { issueId } = await sendError(request, project.dsn, {
      ...error,
      release: 'app@2.0.0',
    });

    await page.goto(`/projects/${project.id}/issues/${issueId}`);
    await page.getByRole('button', { name: 'More resolve options' }).click();
    await page
      .getByRole('menuitem', { name: 'Resolve in current release' })
      .click();
    await expect(page.getByText('In app@2.0.0', { exact: true })).toBeVisible();

    // A tenant still on the old build.
    await sendError(request, project.dsn, { ...error, release: 'app@1.0.0' });
    await page.reload();
    await expect(
      page.getByRole('button', { name: /^Unresolve/ }),
    ).toBeVisible();
    await expect(page.getByText('In app@2.0.0', { exact: true })).toBeVisible();

    await sendError(request, project.dsn, { ...error, release: 'app@2.0.0' });
    await page.reload();
    await expect(
      page.getByRole('button', { name: 'Resolve', exact: true }),
    ).toBeVisible();
    await expect(
      page.getByText('detected a regression in app@2.0.0'),
    ).toBeVisible();
  });

  test('resolving in a release chosen from the list', async ({
    page,
    request,
  }) => {
    const project = await createProject(request);
    const error = { type: 'PickedError', value: unique('picked') };
    for (const release of ['app@1.0.0', 'app@2.0.0']) {
      await sendError(request, project.dsn, { ...error, release });
    }
    const { issueId } = await sendError(request, project.dsn, {
      ...error,
      release: 'app@3.0.0',
    });

    await page.goto(`/projects/${project.id}/issues/${issueId}`);
    await page.getByRole('button', { name: 'More resolve options' }).click();
    await page
      .getByRole('menuitem', { name: 'Resolve in another release…' })
      .click();
    const dialog = page.getByRole('dialog');
    // Narrowed by the server, as a project may have more than one page.
    await dialog.getByPlaceholder('Filter by version').fill('2.0');
    await dialog.getByRole('combobox', { name: 'Release' }).click();
    await expect(page.getByRole('option', { name: 'app@3.0.0' })).toBeHidden();
    await page.getByRole('option', { name: 'app@2.0.0' }).click();
    // A search that hides the choice drops it.
    await dialog.getByPlaceholder('Filter by version').fill('nothing-like-it');
    await expect(
      dialog.getByRole('button', { name: 'Resolve' }),
    ).toBeDisabled();
    await dialog.getByPlaceholder('Filter by version').fill('2.0');
    await dialog.getByRole('combobox', { name: 'Release' }).click();
    await page.getByRole('option', { name: 'app@2.0.0' }).click();
    await dialog.getByRole('button', { name: 'Resolve' }).click();
    await expect(page.getByText('In app@2.0.0', { exact: true })).toBeVisible();
    await expect(
      page.getByText('marked this issue as resolved in app@2.0.0'),
    ).toBeVisible();

    await sendError(request, project.dsn, { ...error, release: 'app@1.0.0' });
    await page.reload();
    await expect(page.getByText('In app@2.0.0', { exact: true })).toBeVisible();

    await sendError(request, project.dsn, { ...error, release: 'app@3.0.0' });
    await page.reload();
    await expect(
      page.getByRole('button', { name: 'Resolve', exact: true }),
    ).toBeVisible();
  });
});

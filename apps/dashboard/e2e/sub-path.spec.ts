import type { Page } from '@playwright/test';
import { subPathServerURL, subPathURL } from '../playwright.config';
import {
  ADMIN,
  createProject,
  expect,
  sendError,
  test,
  unique,
} from './support';

// Rustrak at `/rustrak` of a host it shares, behind a proxy that removes the
// prefix and answers 404 for the rest of the host (`sub-path-proxy.mjs`).
test.use({ storageState: { cookies: [], origins: [] } });

async function signIn(page: Page) {
  await page.getByLabel('Email').fill(ADMIN.email);
  await page.getByLabel('Password', { exact: true }).fill(ADMIN.password);
  await page.getByRole('button', { name: 'Log in' }).click();
}

test('under a sub-path, the reader signs in, opens an issue and never leaves it', async ({
  page,
  playwright,
}) => {
  // Straight to the server: its session cookie is for `/rustrak` only, so
  // it is carried by hand to the helpers, which ask at the root.
  const login = await page.request.post(`${subPathServerURL}/auth/login`, {
    data: ADMIN,
  });
  const cookie = login.headers()['set-cookie'].split(';')[0];
  const admin = await playwright.request.newContext({
    baseURL: subPathServerURL,
    extraHTTPHeaders: { cookie },
  });
  await page.context().clearCookies();
  const project = await createProject(admin);
  const type = unique('SubPathError');
  // Through the proxy: the DSN carries the sub-path.
  const { issueId } = await sendError(admin, project.dsn, {
    type,
    value: 'sent to a DSN with a path',
  });

  const strays: string[] = [];
  page.on('request', (request) => {
    const url = new URL(request.url());
    if (
      url.origin === new URL(subPathURL).origin &&
      !url.pathname.startsWith('/rustrak/')
    )
      strays.push(url.pathname);
  });

  const issue = `${subPathURL}/projects/${project.id}/issues/${issueId}`;
  const heading = page.getByRole('heading', { level: 1 });
  await page.goto(issue);
  await expect(page).toHaveURL(`${subPathURL}/login`);
  await signIn(page);
  await expect(page).toHaveURL(new RegExp(`^${issue}`));
  await expect(heading).toHaveText(type);

  const session = (await page.context().cookies(issue)).find(
    ({ name }) => name === 'rustrak_session',
  );
  expect(session?.path).toBe('/rustrak');

  await page.reload();
  await expect(heading).toHaveText(type);

  await page.getByRole('link', { name: 'Issues', exact: true }).first().click();
  await expect(page).toHaveURL(
    new RegExp(`^${subPathURL}/(projects/${project.id}/)?issues`),
  );
  await page
    .getByRole('link', { name: new RegExp(type) })
    .first()
    .click();
  await expect(heading).toHaveText(type);

  expect(strays).toEqual([]);
});

test('opened by its internal address, a server under a sub-path keeps the reader signed in', async ({
  page,
}) => {
  // A deep link, so the address has to survive the move and the sign-in.
  await page.goto(`${subPathServerURL}/settings/team?from=mail`);
  await expect(page).toHaveURL(`${subPathServerURL}/rustrak/login`);
  await signIn(page);
  const team = new RegExp(`^${subPathServerURL}/rustrak/settings/team`);
  await expect(page).toHaveURL(team);
  await page.reload();
  await expect(page).toHaveURL(team);
  await expect(page.getByText(ADMIN.email).first()).toBeVisible();
});

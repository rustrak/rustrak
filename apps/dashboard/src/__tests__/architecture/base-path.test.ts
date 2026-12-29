import { readdirSync, readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { projectFiles } from 'archunit';
import { describe, expect, it } from 'vitest';
import { isTestFile, posix, withoutComments } from './predicates';

/**
 * The dashboard may be served under a sub-path (`shared/lib/base-path.ts`).
 *
 * An address that skips `withBase` works at the root of a host, which is where
 * everyone develops, and asks another application for it under a sub-path.
 * And a sub-path named like one of the dashboard's own pages is one the
 * router cannot tell from the page, so the server refuses it from a list this
 * keeps true.
 */

const here = dirname(fileURLToPath(import.meta.url));

/** `'/api/…'` as a string of its own, not as the argument of a base helper. */
const BARE_SERVER_PATH =
  /(?<!\b(?:withBase|absoluteUrl)\(\s*)['"`]\/(?:api|auth|mcp|public|assets)\b/;

/** The helpers themselves, and the route tree, which names routes. */
const isExempt = (path: string) =>
  /src\/(shared\/lib\/base-path|routeTree\.gen)\.ts$/.test(posix(path));

const breaksUnderSubPath = (source: string) => {
  const code = withoutComments(source);
  return BARE_SERVER_PATH.test(code) || code.includes('location.origin');
};

/** `const DASHBOARD_PATHS: [&str; N] = [...]` in `base_path.rs`. */
function reservedByServer(): string[] {
  const source = readFileSync(
    resolve(here, '../../../../server/src/middleware/base_path.rs'),
    'utf8',
  );
  const list = /const DASHBOARD_PATHS: \[&str; \d+\] = \[([^\]]*)\]/.exec(
    source,
  );
  if (!list) throw new Error('base_path.rs no longer declares DASHBOARD_PATHS');
  return [...list[1].matchAll(/"([^"]+)"/g)].map((match) => match[1]);
}

/** The first segment of every route, and every directory of the build. */
function dashboardPaths(): string[] {
  const routes = ['../../routes', '../../routes/_authenticated'].flatMap(
    (folder) =>
      readdirSync(resolve(here, folder))
        .map((name) => name.replace(/\.tsx$/, ''))
        .filter((name) => !/^[-_]|^index$/.test(name)),
  );
  const directories = readdirSync(resolve(here, '../../../public'), {
    withFileTypes: true,
  })
    .filter((entry) => entry.isDirectory())
    .map((entry) => entry.name);
  return [...new Set([...routes, ...directories, 'assets'])].map(
    (name) => `/${name}`,
  );
}

describe('the dashboard works under a sub-path', () => {
  it('tells a bare address from one with its base', () => {
    expect(breaksUnderSubPath("fetch('/api/projects')")).toBe(true);
    expect(breaksUnderSubPath('src={`/api/x`}')).toBe(true);
    expect(breaksUnderSubPath('window.location.origin + path')).toBe(true);
    expect(breaksUnderSubPath('withBase(\n  `/api/x`,\n)')).toBe(false);
    expect(breaksUnderSubPath("absoluteUrl('/mcp')")).toBe(false);
  });

  it('asks this server for nothing without the base', async () => {
    const rule = projectFiles()
      .inFolder('src/**')
      .shouldNot()
      .adhereTo(
        (file) =>
          !isTestFile(file.path) &&
          !isExempt(file.path) &&
          breaksUnderSubPath(file.content),
        'names an address of this server without `withBase` or `absoluteUrl`',
      );

    await expect(rule).toPassAsync();
  });

  it('has every path of its own refused as a sub-path by the server', () => {
    expect(reservedByServer().sort()).toEqual(dashboardPaths().sort());
  });
});

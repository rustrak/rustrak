# Dashboard end-to-end tests

Playwright drives the compiled dashboard in Chromium against the real Rust
server, on a fresh SQLite file, served from one origin the way Rustrak ships
(`start-server.sh`). Nothing is mocked: a test goes red when the page, the API
or the contract between them breaks.

```bash
pnpm --filter @rustrak/dashboard exec playwright install --with-deps chromium   # once
pnpm turbo run build --filter=@rustrak/dashboard   # the suite serves dist/
pnpm --filter @rustrak/dashboard test:e2e           # starts the server itself
pnpm --filter @rustrak/dashboard exec playwright test --ui   # to debug one

# Coverage, as CI measures it for the README badge
pnpm --filter @rustrak/dashboard exec vite build --sourcemap
E2E_COVERAGE=1 pnpm --filter @rustrak/dashboard test:e2e   # -> coverage-e2e/lcov.info
```

Locally a server already on `:8790` is reused (`reuseExistingServer`), so
restart it after rebuilding the dashboard: it reads `index.html` at startup.

## What earns a test here

A test belongs here only if it is **a journey a user depends on, that no unit
or Rust test can see**: it needs the page, the router, the API and the
database at once. Rank by risk (impact × likelihood: data loss, security, a
user locked out, an error nobody hears about), push each rule to the lowest
layer that proves it, and stop. A page that merely renders is not a test:
it passes while every button on it is broken.

Each row below was proved by breaking that one behaviour in `src/` and
watching that test, and only that test, go red.

| Journey | Test | The bug it catches |
|---|---|---|
| **Getting started** | | |
| Create a project, send an error to the DSN the page shows | `onboarding` | A wrong DSN on the setup page |
| **Signing in** | | |
| A link to an issue survives the login | `auth` | Landing on `/projects` instead |
| A wrong password is refused, without saying which field | `auth` | Credentials error shown as a server failure |
| Signing out ends the session on the server | `auth` | A logout that only clears the browser |
| **Triage** | | |
| An issue shows the exception and the frame that threw | `issues` | A frame without its line |
| Resolve moves it from Open to Resolved, after a reload | `issues` | Resolve sending the wrong status |
| Resolved in the current release, an older build keeps it resolved and that release reopens it | `issues` | "Current release" sent as a plain resolve |
| Resolving in a release picked from the list, only it or a later one reopens it | `issues` | The picker resolving in another release than the one chosen |
| Resolving the selected issues leaves the rest open | `issues` | A bulk action that drops part of the selection |
| A deleted issue is gone, not hidden (the API answers 404) | `issues` | Delete aimed at the wrong issue |
| Assign to yourself shows "Me" in the list | `issues` | An assignment that sends nobody |
| A comment is kept after a reload | `issues` | A comment that loses its text |
| Every event of an issue can be read, not only the latest | `issues` | An unreachable previous event |
| A search narrows the list and survives a reload | `issues` | Search not read back from the URL |
| The all-projects list names each issue's project | `issues` | Rows labelled with another project |
| Its Resolved filter lists what every project resolved, and keeps the search | `issues` | The state not sent to the API, or the search dropped with it |
| **Everything else an SDK sends** | | |
| A replay plays back the page the browser recorded | `replays` | A player that never starts, or a recording it cannot rebuild |
| A recorded session is rebuilt at any moment, back as well as forward | `replays` | A seek back that keeps what came later, or a recorded change the player does not apply |
| A hostile recording runs nothing, and a broken one still plays | `replays` | A recorded page that can run script in the dashboard, or one bad node blanking the replay |
| A phone replay plays its videos one after another, and any moment of them | `replays` | A `replay_video` that is not read or served, or a player stuck at the end of a video |
| The timeline and the activity beside it are the same events | `replays` | A mark that cannot be picked, one that opens a row a filter hides, or a player the keyboard does not reach |
| The list is sorted by a column and searched by what a replay says | `replays` | A sort or a search the API does not receive, or an address that loses it |
| A rage click opens an issue that shows what was clicked and plays the session, until the project turns it off | `replays` | A rage click that raises nothing, an issue without its evidence or replay, or a switch that does not reach ingest |
| An error sent during a replay shows it on the issue, and opens it with the error listed | `replays` | An event whose replay is not read, or a replay without its errors |
| A release lists the issues first seen in it | `telemetry` | The release page reading another release |
| A transaction shows its duration and opens its spans | `telemetry` | Samples filtered away |
| Jobs narrows the performance figures and endpoints, after a reload too | `telemetry` | The kind not sent to one of the two reads |
| The Queries tab groups a query run with other values, keeps the tab after a reload and opens where it runs | `telemetry` | The tab not read back from the URL, or a row opening the wrong query |
| The overview lists the queries that take the most time, and one opens its page | `telemetry` | The panel reading nothing, or a row opening the wrong query |
| The overview shows its four figures whole | `telemetry` | The queries panel under them taking their height, the values cut off |
| The Queries tab ranks by the slowest run when the address asks for it, and the least time first when the header asks | `telemetry` | The sort, or its direction, dropped before it reaches the API |
| Logs can be searched by message | `telemetry` | The search ignored |
| Logs narrowed to one environment stay narrowed after a reload, and a line opens in place with its attributes | `telemetry` | The environment not sent to the API |
| A metric is listed with its samples and opens on its page; an attribute splits it and sums each value, filtering by it narrows the samples and survives a reload, and a sample opens its trace's logs | `telemetry` | The attribute filter not sent to the API, or the split's sums |
| A monitor made from the metric on screen opens the alerts form filled in, and is listed under alerts with its rule and its filters | `telemetry` | The monitor saved without the query it was made from |
| A long log attribute opens in full from its row, line breaks kept | `telemetry` | A stack trace cut to one line with an ellipsis (#649) |
| Opening another log line keeps it where it was clicked, with one open above it | `telemetry` | The router's scroll restoration moving the list on `?selected=` |
| Resolved feedback leaves the inbox | `telemetry` | Feedback muted instead of resolved |
| Feedback resolved from every project's page is found there, and reopened | `telemetry` | A mailbox no control reaches, or one that drops the project picked |
| A failed check-in through the page's URL marks the monitor failing | `crons` | A failed run reported as OK |
| A new-issue alert POSTs to its webhook | `alerts` | An alert saved without its channel |
| Resolving an issue POSTs to the webhook of a `resolved` alert | `alerts` | The alert worker never firing resolutions |
| An alert made from an uptime monitor's page is saved for outages only, down and back up | `alerts` | The link's filter or triggers lost on the way to the form |
| An alert with several triggers says its minimum of events is for new issues | `alerts` | The minimum read as a limit on every trigger |
| An address mixing a metric monitor with triggers saves the triggers alone | `alerts` | The form opening on a trigger it cannot save |
| **Settings and access** | | |
| A renamed project is listed by its new name | `settings` | The name never sent |
| A deleted project is gone and its DSN refuses events | `settings` | A delete that never reaches the server |
| A member sees a project only once added to it | `settings` | A member added without a role |
| A project told not to store IP addresses keeps the choice | `settings` | The switch never saved |
| A scrubbing rule whose source is picked from an event's fields scrubs the events after it | `settings` | A rule never saved, or an event id that loads no suggestions |
| What was scrubbed is marked on the event, with the rule that did it | `settings` | Redactions shown as ordinary values, or a value taken out shown as `null` |
| An API token works until revoked | `settings` | A revoke that never reaches the server |
| A changed password replaces the old one | `settings` | The old password kept |
| The chosen language is kept on the account | `settings` | The language not saved |
| The logo reopens a page on its default view, a different order picked on the page stays | `saved-views` | The default skipped on a second visit, or forced over the reader's pick |
| An invited member sets a password and is signed in | `team` | Accepting that does not sign in |
| Under a sub-path: sign in, back to the issue, reload, and no request outside it | `sub-path` | An address without the base path, or a session cookie for the whole host |
| Under a sub-path, the server's internal address signs in too | `sub-path` | A session cookie the page's own address does not send |
| On a phone, the tab bar reaches an issue | `mobile` | The tab pointing elsewhere |
| On a phone, a settings header keeps its title whole | `mobile` | Actions crushing the title to an ellipsis (#579) |
| On a phone, a scope filter shows its whole name | `mobile` | Filters in equal shares, cutting "Environment" beside "14d" |

Not here, on purpose: validation messages, formatting, a component's states,
every filter and every column. Those are Vitest's (`src/**/*.test.ts`) or the
server's (`cargo test`). Not covered yet: GitHub (needs an app), SSO (needs an
identity provider), the agents pages (need gen_ai spans) and session health.

## Rules

These follow the most used Playwright skill for coding agents
([testdino-hq/playwright-skill](https://github.com/testdino-hq/playwright-skill):
`qa/test-design.md`, `qa/test-review.md`) and Playwright's own
[best practices](https://playwright.dev/docs/best-practices).

1. **Assert the outcome, not that something is on screen.** Ask: *would this
   test pass if the feature were broken?* If the assertion could be written
   without knowing the requirement, it is not one. Read the result back from
   the server: reload, or ask the API.
2. **Setup through the API, the journey through the UI.** `support.ts` creates
   projects, users and data the way an SDK or a script would. Sign-in is done
   once in `auth.setup.ts`; only `auth.spec.ts` uses the login form.
3. **Unique data per test** (`unique()`), never shared rows: tests run in
   parallel against one database and nothing is cleaned up.
4. **Never `browser.newContext()` bare**: it inherits the admin session, and
   signing in from it ends that session for every other test. Use
   `freshContext()`.
5. **Locators a user would use**: `getByRole` with a name, `getByLabel`. No CSS
   classes, no XPath; `nth()` only where order is the behaviour. A
   `data-testid` only when there is no accessible name, and that is an
   accessibility bug first.
6. **Web-first assertions, no sleeps.** Before navigating away after an action,
   wait for its visible result: a `goto` or `reload` aborts a request still in
   flight. Background work (event digestion) is waited for with `expect.poll`.
   After choosing from a menu or a list, wait for it to close before clicking
   the dialog behind it. Biome's Playwright rules lint the rest.
7. **No `test.skip`, `test.fixme` or `.only` committed.** CI forbids `.only`.
8. **Prove it can fail.** Before merging a new test, break the behaviour it
   guards (one line in `src/`), rebuild, and watch that test go red. Then run
   it with `--repeat-each=5` to prove it does not flake.

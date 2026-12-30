# @rustrak/server

## 0.42.0

### Minor Changes

- [`029e141`](https://github.com/rustrak/rustrak/commit/029e14198ff0f0a84b3db38c6f2b950867644d72) Thanks [@AbianS](https://github.com/AbianS)! - Connect GitLab.com or a self-managed GitLab: stack frames link to their line, issues stay in sync both ways, commits resolve errors and new errors can open GitLab issues (@Harry813). Rustrak can be served under a sub-path of a shared host, and the dashboard speaks Traditional Chinese (@DingWeizhe) and Brazilian Portuguese (@vagkaefer). Source mapped frames are named after the function they are in (@byvict) and show the right code when two sources share a path (@danez). The all-projects issues page filters by state, and a negative alert cooldown is refused (@vagkaefer). Rustrak writes less to disk per event.

## 0.41.0

### Minor Changes

- [`e552d14`](https://github.com/rustrak/rustrak/commit/e552d14c189cf826a7138fe418ba5e71517adbfb) Thanks [@AbianS](https://github.com/AbianS)! - Personal data is filtered out before it is stored, in every project: passwords, tokens, card numbers and the like by default, plus your own rules in the format of Sentry's Advanced Data Scrubbing, with an editor in the dashboard. Rustrak receives OpenTelemetry traces over OTLP/HTTP (@ysemennikov). A short id opens its issue from the search or Cmd+K, and the event page shows the request's body, query string and cookies. Source maps resolve the exact column, and package frames are no longer marked as the app's (@byvict).

## 0.40.2

### Patch Changes

- [`eabfe2f`](https://github.com/rustrak/rustrak/commit/eabfe2fbd95dde19668a444c288aa8658a484ae7) Thanks [@AbianS](https://github.com/AbianS)! - Two security fixes. The HTTP cron check-in endpoint refuses a body past 100 KiB once decoded, so a small compressed request can no longer exhaust the server's memory (GHSA-q943-xpvh-m49v, reported by @boy00720). An account created by accepting an invitation is never linked to an SSO identity on the provider's word: SSO asks for its password first, whatever `OIDC_LINK_EXISTING_ACCOUNTS` says, and a migration applies the same to accounts already created from an invitation (GHSA-mww7-2jq3-3v5p, reported by Adam Palmer of CWA Security, @adam-palmer1).

## 0.40.1

### Patch Changes

- [`f6932c1`](https://github.com/rustrak/rustrak/commit/f6932c11f3be51e4368401ad4989ef2b645268c0) Thanks [@AbianS](https://github.com/AbianS)! - Security fix for uptime monitoring (GHSA-9447-8gg6-5rhc, reported by Qedix, @qedix): checks and alert deliveries never reach link-local or cloud metadata addresses, a check's reason no longer quotes the response, and a request the server makes for a user never gets the trust of `RUSTRAK_AUTH_TRUSTED_NETWORKS`. `RUSTRAK_UPTIME_ALLOW_PRIVATE_NETWORKS=off` closes private networks to checks. Plugins can offer permission-protected routes as MCP tools (@HassanHeydariNasab), and queries from v2 spans are read from `db.query.text` (@simpros).

## 0.40.0

### Minor Changes

- [`6d66105`](https://github.com/rustrak/rustrak/commit/6d66105cd613410ebc37fa6e3376ae4e10aceae6) Thanks [@AbianS](https://github.com/AbianS)! - Session Replay: receive, store and play browser and mobile replays from the Sentry SDKs, with a Replays page, a player, replays on issues and events, rage click and hydration error issues, and a Session replays permission (@ymajoros). Alert rules can have several triggers and fire when an issue is resolved, and an uptime monitor creates an alert for its outages in one click. Error timestamps are corrected for device clock drift and clamped when more than 60 seconds ahead, as Relay does (@WahidinAji). Cron check-ins lock only their own monitor on PostgreSQL, so one stalled monitor no longer times out the others (@ysemennikov).

## 0.39.1

### Patch Changes

- [`e88f185`](https://github.com/rustrak/rustrak/commit/e88f185f989f707b39ec41029cdade801250ce6d) Thanks [@AbianS](https://github.com/AbianS)! - Archive an issue until it escalates, for a set time, or until it gets a number of events or users, with an Escalating alert trigger. Projects and `RUSTRAK_SCRUB_IP_ADDRESSES` can stop storing client IP addresses. Copy an event as Markdown, manage alert rules and read alert history through MCP, plugins that send through the instance's integrations, project pages grouped in the sidebar, and an issue list that opens on the sort last picked.

## 0.39.0

### Minor Changes

- [`dba72ea`](https://github.com/rustrak/rustrak/commit/dba72ea54addfdfe293c3358616f918ecb612e54) Thanks [@AbianS](https://github.com/AbianS)! - Exceptions are grouped by their stack trace, as Sentry does, and existing issues move to the new key with their next event. Plugins can read and act on issues and projects through `ctx.issues()`. A New event alert trigger, with alert cooldowns now counted per issue. `RUSTRAK_AUTH_TRUSTED_NETWORKS` signs requests from trusted networks in as the owner. Source maps and debug files are stored compressed with zstd and get their own retention. The User context shows custom fields, and nested event data renders as a tree.

## 0.38.2

### Patch Changes

- [`8bba74f`](https://github.com/rustrak/rustrak/commit/8bba74ff3aef848b188ecedb6d8a05a2be0e5714) Thanks [@AbianS](https://github.com/AbianS)! - Admins can create SSO accounts before the first sign-in, from Settings > Members, `POST /api/team` or the MCP `create_team_member` tool. Linux and Android NDK native events are symbolicated with ELF debug files (@5aaee9). The dashboard draws ANSI colours in logs, issue titles and exceptions (@Goldloli), adds a Korean locale (@everyt) and keeps the selected time window across pages. Plugins can subscribe to issue, release and monitor events. Also includes SSO account linking fixes and serde_json 1.0.157 for RUSTSEC-2026-0649.

## 0.38.1

### Patch Changes

- [`1e7aa0b`](https://github.com/rustrak/rustrak/commit/1e7aa0beb2dcb4fd9b14897847a391a487b50a9b) Thanks [@AbianS](https://github.com/AbianS)! - Forward a project's incoming events to a Sentry DSN, so Sentry keeps receiving them while you try Rustrak. Filter the projects list by platform and by recent activity. The Docker image now has a `HEALTHCHECK`, run by the new `rustrak healthcheck` subcommand. Built with Rust 1.100 and edition 2024.

## 0.38.0

### Minor Changes

- [`d617bd4`](https://github.com/rustrak/rustrak/commit/d617bd43e85795ec23d951ecf01fae6ea6b96946) Thanks [@AbianS](https://github.com/AbianS)! - Two-factor sign-in with an authenticator app, asked on password, SSO and SSO linking, with recovery codes, admin reset, security emails and `OIDC_TRUST_PROVIDER_MFA` (@nasrulgunawan). Application metrics from Sentry `trace_metric` items, with metric pages, metric monitors, an API, MCP tools and a `metrics` permission. N+1 query detection that raises performance issues, tuned with `RUSTRAK_N_PLUS_ONE_*` variables (@Florian95). Uptime assertions on status code, headers and JSON body, in Sentry's format. Alert rules filter by issue type. Artifact bundles are assembled on disk one chunk at a time instead of in memory (@DanMeon).

## 0.37.0

### Minor Changes

- [`283cbfa`](https://github.com/rustrak/rustrak/commit/283cbfae2ff143ecceac3f059dab696974c50577) Thanks [@AbianS](https://github.com/AbianS)! - Uptime monitoring: Rustrak requests a URL on an interval, opens an issue after consecutive failures and resolves it on recovery, with dashboard pages, MCP tools and an `uptime` RBAC resource. Uptime checks and cron check-ins are their own storage kinds, and cron check-ins no longer have a fixed 90-day purge. Plugins gain scheduled tasks, background jobs and outbound HTTP to declared hosts. An API token can create narrower tokens, revoked with it. Unsupported permission pairs return a 400 naming the pair. Performance, queries and agent traces sort both ways (@Florian95). Streamed query spans keep their transaction, and an endpoint's totals sum every run (@simpros).

## 0.36.1

### Patch Changes

- [`2076469`](https://github.com/rustrak/rustrak/commit/207646950b4fa8d310a04a2a4f4ddf7cbd6dcd13) Thanks [@AbianS](https://github.com/AbianS)! - Alert channel secrets are never returned by the REST API or MCP and survive an update that leaves them out or sends the mask back. The performance page and Queries tab read their window from the index instead of every span, and the overview uses far less memory. MCP OAuth accepts CIMD clients such as ChatGPT that list `none` among their auth methods. Durations are written in the reader's language, and the performance overview, scope bar and DataTable columns lay out correctly (@Florian95).

## 0.36.0

### Minor Changes

- [`ff901bd`](https://github.com/rustrak/rustrak/commit/ff901bd809acbe8fa49ab20bcf99effb246c72d3) Thanks [@AbianS](https://github.com/AbianS)! - Performance overview with a web/jobs switch, a Queries tab that groups database spans by shape (@Florian95), and a time breakdown per endpoint. Logs filter by attribute, and every filter takes several values. Mattermost preset for custom webhooks and a fuller text fallback in Slack alerts. Japanese locale (@KazuumiN). The MCP server and its OAuth sign-in follow DASHBOARD_URL and plugin public files stay on PUBLIC_URL (@lutek). The thread view shows the whole exception chain and reads the nulls sentry-ruby sends (@Florian95). The session aggregator flush takes its write lock up front (@amartidandqdq).

## 0.35.0

### Minor Changes

- [`0cb5660`](https://github.com/rustrak/rustrak/commit/0cb5660691362ed4d2d2edbb67e99770fa368015) Thanks [@AbianS](https://github.com/AbianS)! - Auto resolve: a project setting (1 to 720 hours) that resolves unresolved issues once they go that long without an event, checked every 10 minutes and mirrored to GitHub. Logs keep their environment, with an Environment filter and a table whose lines open in place. The server gives memory back after ingest bursts: variable-size inserts are no longer cached, the SQLite pool defaults to 4 connections, and password hashing runs one at a time. Project cards keep their figures inside the card.

## 0.34.1

### Patch Changes

- [`6d9d141`](https://github.com/rustrak/rustrak/commit/6d9d14179366bedc1d90c86ae561e7b124f4d2a1) Thanks [@AbianS](https://github.com/AbianS)! - Plugins use less memory and fewer threads: installing one no longer leaves compiler memory resident, every call runs on one shared pool of four threads with a queue that answers 503 after five seconds, a plugin that sleeps past its time budget is stopped at once, and a `noexec` plugin directory no longer recompiles plugins at every boot. Settings › Plugins becomes a searchable catalog with a plugin's README before installing it and `rustrak-plugin new` is interactive.

## 0.34.0

### Minor Changes

- [`3ae1d4b`](https://github.com/rustrak/rustrak/commit/3ae1d4b2fa27a9cd8a3edd8d3eb5dc0559a43b08) Thanks [@AbianS](https://github.com/AbianS)! - Plugins (beta). Rustrak installs and runs plugins compiled to WebAssembly components, each sandboxed per request with its own SQLite file, settings, permissions and pages in the dashboard, installed from a signed registry or a `.rtp` package. The plugin SDK ships with each release: `@rustrak/plugin` (the `rustrak-plugin` CLI and the UI framework) on npm and the `rustrak-plugin` crate on crates.io. `@rustrak/client` gains the plugin and plugin storage endpoints.

## 0.33.0

### Minor Changes

- [`c4d1b6c`](https://github.com/rustrak/rustrak/commit/c4d1b6c92bbc16a08eed4d062ccf714877a8a83d) Thanks [@AbianS](https://github.com/AbianS)! - Security audit fixes: password login is rate limited and no longer reveals which accounts exist, the first SSO login on an empty instance must come from `OIDC_ADMIN_GROUPS`, SSO auto-links only into verified emails, cross-site session requests are refused, frame and artifact-bundle limits, per-integration SMTP credentials and public SMTP hosts, and secrets kept out of logs. `RUSTRAK_BOOTSTRAP_TOKEN` takes its value and never prints it, and the Docker image keeps the ingest queue on `/data`. The projects list gets search, sort by recent activity, creation or name, and saved views; the sidebar shows every project, and each user can sort, hide and reorder them. sentry-cli's organization-level releases API (`releases new`, `finalize`, `set-commits`, `deploys`, `list`, `info`, `delete`) with release deploys and commits. The Reactivated alert, which could never fire, is removed. Ingestion matches Relay on item size limits, Python log levels, offset-less timestamps, per-entry log and span parsing, and session clock drift and errored counts. PostgreSQL hash columns become `VARCHAR` so their indexes are used. The issue culprit is computed as Sentry does (@HEOJUNFO), and an email alert still reaches the other recipients when one is refused (@HEOJUNFO).

## 0.32.0

### Minor Changes

- [`a33d324`](https://github.com/rustrak/rustrak/commit/a33d324891193646171b009e5f472f27574ed190) Thanks [@AbianS](https://github.com/AbianS)! - Web vitals from the browser SDK (LCP, INP, CLS, FCP and TTFB) are stored per page load and scored as Sentry scores them, with what each one was about: the LCP element and resource, the shifted element, the interaction target, the device and the network. Six new `/api/projects/{project_id}/web-vitals` endpoints read them per page, device, browser and element, and `@rustrak/client` gains `webVitals`. Browser projects get a Web Vitals page with the Core Web Vitals verdict, where to start, the pages ranked by what they cost, and a page per vital with how to fix it and its worst page loads.

## 0.31.0

### Minor Changes

- [`69d40a0`](https://github.com/rustrak/rustrak/commit/69d40a00187a6e03a119fd6610102eb25773555c) Thanks [@AbianS](https://github.com/AbianS)! - Release-aware resolutions: releases are ordered by semver (or by creation date when a project does not use semver) and created from the first event that names them, issues can be resolved in the current release or in a chosen one, and a regression reopens an issue only for an event from the fix release or later, so a staggered rollout no longer reopens it. `statusDetails` is now camelCase (`inNextRelease`, `inRelease`) on the issue API, bulk update and MCP tool. New declarative bootstrap file (`RUSTRAK_CONFIG=rustrak.toml`) that declares the superuser, projects with fixed ids and DSNs, and API tokens. OIDC discovery runs in the background with retries, so an unreachable provider no longer stops the server (@Goldloli). The transaction failure rate leaves out `cancelled` and `unknown`, as Sentry does (@Goldloli). Check-in ids that are not RFC 4122 UUIDs no longer break the Crons page (@HEOJUNFO). Settings header actions wrap on phones. `url` bumped to 2.5.9 for RUSTSEC-2026-0592.

## 0.30.1

### Patch Changes

- [`ed9d8d9`](https://github.com/rustrak/rustrak/commit/ed9d8d9a227ab30aea659bdc13dc016b19505e2d) Thanks [@AbianS](https://github.com/AbianS)! - A transaction built from a streamed segment root now gets a valid RFC 9562 (version 8) UUID, so the dashboard no longer rejects it, and a migration repairs the ids 0.30.0 stored (@janatjak)

## 0.30.0

### Minor Changes

- [`8e6aeec`](https://github.com/rustrak/rustrak/commit/8e6aeec184a542a32ae1a8b91f03d9356aa1896e) Thanks [@AbianS](https://github.com/AbianS)! - Database spans take about half the space: a span's description is stored once per project, parent and segment ids take 8 bytes, and a transaction's spans no longer repeat its platform, release and environment (`spans` table −42% on PostgreSQL, −50% on SQLite). Span and performance reads stay fast on tens of millions of rows (span list 97 s to 20 ms on 42M spans) with two new indexes, list totals capped at 1000 (`total_capped`) and a 90-day window on the transaction and span lists. Deleting a project answers at once and removes its rows in the background. Spans streamed by JavaScript SDK 11 show up in Performance as transactions. Spans without an op get `default` or the op Relay infers. Measurements and reports by (@janatjak).

## 0.29.0

### Minor Changes

- [`3f44929`](https://github.com/rustrak/rustrak/commit/3f44929cb735ed4871505b6098f91627138217c8) Thanks [@AbianS](https://github.com/AbianS)! - Events, transactions and spans take far less disk: payloads are stored zstd-compressed with per-instance dictionaries, spans are no longer duplicated inside transactions, unused span indexes are dropped and retention now deletes standalone spans. On PostgreSQL, Compact tables on the Storage page rewrites the tables with `VACUUM FULL` to give the space back, and autovacuum runs at 1% dead rows. New `OIDC_GROUP_ROLES` maps provider groups to project roles on every SSO login (@rane-keba). Deleting an issue returns to the issue list, and lettre 0.11.24 fixes the RUSTSEC SMTP advisories. Upgrading is one-way: back up first, since v0.28.0 cannot start on a migrated database.

## 0.28.0

### Minor Changes

- [`886870e`](https://github.com/rustrak/rustrak/commit/886870ed93936cae216a910c0ba986ff6bdaba57) Thanks [@AbianS](https://github.com/AbianS)! - The dashboard is now an installable PWA (web app manifest and an assets-only service worker) with a mobile shell. The session cookie is persistent: 14-day sliding idle timeout and 30-day absolute lifetime.

## 0.27.1

### Patch Changes

- [`8d452c8`](https://github.com/rustrak/rustrak/commit/8d452c85be2ff86f60ebf3d79d90a9a900c235c2) Thanks [@AbianS](https://github.com/AbianS)! - A 24-hour clock setting in Preferences, stored per user and left to the reader's language until they choose (@janatjak). The dashboard loads much less on first visit: pages leave the entry chunk, assets ship precompressed as Brotli and gzip and are served as they are, and the API client validates with Zod Mini. Signing in now applies the reader's saved language, timezone and clock straight away (@janatjak), and a stale session answer no longer undoes a sign-in.

## 0.27.0

### Minor Changes

- [`4e2099d`](https://github.com/rustrak/rustrak/commit/4e2099d729480c11fc6ec20ea6bd738056cb163c) Thanks [@AbianS](https://github.com/AbianS)! - The digest commits events in batches through one writer: memory at rest drops from about 74 MB to 24 MB, and a backlog drains in less than half the time. The dashboard's event queries get the indexes they need and redundant ones are dropped. The first start after upgrading builds those indexes before the server opens its port, so it takes longer on a large database. Ingest answers 503 with `Retry-After` while the database is unavailable, the backlog is full (`INGEST_MAX_PENDING_EVENTS`) or the disk is nearly full (`INGEST_MIN_FREE_DISK_MB`). Shutdown drains the digest, and events that cannot be stored move to `dead/`. A numeric environment variable that does not parse now stops startup. Also: saved views on every list page, one Issues page for every project's errors and user feedback (also served as Sentry's `GET /api/0/organizations/{org}/issues/`), and `OIDC_ADDITIONAL_TRUSTED_AUDIENCES` for Zitadel and Keycloak (@lutek).

## 0.26.0

### Minor Changes

- [`0235e93`](https://github.com/rustrak/rustrak/commit/0235e93678a86ecedc67d8d429563c7c7740f70a) Thanks [@AbianS](https://github.com/AbianS)! - Faster and lighter: ingest accepts about 20 times more events per second with single-digit millisecond latency, the issue list loads about 118 times faster, and the server uses 10% less memory at rest and 43% less after dashboard reads. Sessions now live on the server (everyone signs in once more after upgrading), webhook and Slack alerts no longer reach private networks unless `RUSTRAK_ALERTS_ALLOW_PRIVATE_NETWORKS=on`, `per_page` above 100 answers 400, `/auth/register` and the issue fields `is_resolved`/`is_muted` are removed, and ingest matches Relay on compressed bodies, the legacy `/store/` endpoint and event attachments.

## 0.25.0

### Minor Changes

- [`48c0479`](https://github.com/rustrak/rustrak/commit/48c04791b286e0bc622bf306a65f746d5724bbeb) Thanks [@AbianS](https://github.com/AbianS)! - Add roles built from granular permissions, custom permissions per member and a member page to manage them. API tokens are stored hashed and can be limited to permissions, projects and an expiry date. Invitations can carry a role and a scope and can be sent by email (@LiJoeAllen). The login page is redesigned. Breaking: creating a project now takes `projects:create` and no longer makes the creator its admin, creating a token takes `api-tokens:create` and a signed-in session, the `create_token` MCP tool is gone, `PUT /api/projects/{id}/members` takes `role_ids`, and `DELETE /api/invitations/{id}` takes the invitation id. See the upgrade guide at https://rustrak.dev/upgrading/0-25.

## 0.24.0

### Minor Changes

- [`a53f4e1`](https://github.com/rustrak/rustrak/commit/a53f4e1479c750c3a86738e3825e03891f2b0bf3) Thanks [@AbianS](https://github.com/AbianS)! - The dashboard adopts a new visual identity: charcoal surfaces with a soft light theme, Inter for text, Hugeicons, and every screen moved onto the @rustrak/ui design system.

## 0.23.0

### Minor Changes

- [`c0c4d6b`](https://github.com/rustrak/rustrak/commit/c0c4d6b63b7336faaee85d0507a5ffa053a8bb00) Thanks [@AbianS](https://github.com/AbianS)! - GitHub issues opened from Rustrak start from a draft you can edit: the title, a description with a link back and the latest event in a code block, labels and the assignee's GitHub login. Issue templates set labels, a title prefix and a description footer for the whole instance and for each project, and issues opened automatically use them too. Recent times in the dashboard no longer read as future times (@rookbreezy).

## 0.22.2

### Patch Changes

- [`740c1a7`](https://github.com/rustrak/rustrak/commit/740c1a7b22d84e1401b5b3ca12146639e9ad17fb) Thanks [@AbianS](https://github.com/AbianS)! - The dashboard now responds to every click at once: each page shows its own skeleton while it loads, and changing a filter or a page keeps the current results on screen, dimmed, until the new ones arrive. A crontab monitor run that starts up to 10 seconds before its slot now fills that slot instead of marking it missed (@rookbreezy). Dependencies updated to their latest versions.

## 0.22.1

### Patch Changes

- [`f8285c1`](https://github.com/rustrak/rustrak/commit/f8285c1647c80ce5f08e1d9578527201d1fe89ba) Thanks [@AbianS](https://github.com/AbianS)! - The whole dashboard now reads and writes through TanStack Query, with one shared cache. Going back to a page shows it immediately and refreshes it in the background, saving a change refreshes every page that shows that data, and signing out or switching users empties the cache. Every page uses the same error screen with a retry. The Agents and Storage pages load without timing out on large databases. New partial indexes cover the Agents queries and the per-project count of standalone spans, a page of conversations reads its agent names in one query instead of one per row, and the Agents page defaults to the last 24 hours (`?period=all` shows everything). Storage figures are read at startup and refreshed in the background. GenAI model, agent and tool names are cut to 255 bytes, so spans with long multibyte names no longer fail to insert on PostgreSQL.

## 0.22.0

### Minor Changes

- [`f81efee`](https://github.com/rustrak/rustrak/commit/f81efee04282c6f72c5ed30b62a42233f78f7a55) Thanks [@AbianS](https://github.com/AbianS)! - The dashboard is redesigned end to end on `@rustrak/ui`: projects, settings with integrations as their own pages, overview, issues, issue detail, user feedback, releases, performance, logs, crons, agents, alerts, the login and the command bar. The server gains the endpoints behind it (one log and log volume, agent conversations, releases with per-environment new issues and session health, monitor stats, an endpoint's trend, alert deliveries per day), projects can turn products off and reorder them, and a project can hold several alert rules for one trigger.

## 0.21.1

### Patch Changes

- [`41973e1`](https://github.com/rustrak/rustrak/commit/41973e1d867c30e89e3ed66d7c07a2545a55633b) Thanks [@AbianS](https://github.com/AbianS)! - Debug files for Android, JVM and Apple apps. ProGuard/R8 mappings and JVM source bundles deobfuscate JVM events, and dSYMs with native source bundles symbolicate Apple native events, all uploaded with the Sentry Android Gradle plugin or `sentry-cli` through the new `difs/assemble` and `files/dsyms` endpoints. `@rustrak/client` gains `debugFiles.assemble` and `debugFiles.upload`, and the dashboard shows an event's dist next to its release.

## 0.21.0

### Minor Changes

- [`acc1ff6`](https://github.com/rustrak/rustrak/commit/acc1ff6c2817269472f22155c34998560b50112f) Thanks [@AbianS](https://github.com/AbianS)! - SSO can map OIDC groups to the global admin role (`OIDC_GROUPS_CLAIM`, `OIDC_ADMIN_GROUPS`) and can be made the only way to sign in (`OIDC_DISABLE_PASSWORD_LOGIN`), with the first account kept as a break-glass (@GhaziBenDahmane). Issues and events can be filtered by environment through `?environment=`, `GET /api/projects/{id}/environments` and `environment:` in the Sentry-compatible search, and a stray quote in a search no longer swallows the filters after it. On SQLite, a storage cleanup now gives the freed space back to the disk (@chrisedington), and a database created before this release can be compacted once from the Storage page. Signing in returns to the page that asked for it, including through SSO (@chrisedington), and project keys carried over from Sentry that are not RFC 4122 UUIDs are accepted (@chrisedington).

## 0.20.0

### Minor Changes

- [`c90dcd6`](https://github.com/rustrak/rustrak/commit/c90dcd6b28a7b6a75b3304168c9a1182aaab4bc1) Thanks [@AbianS](https://github.com/AbianS)! - User Feedback: Rustrak ingests Sentry `feedback` and legacy `user_report` envelope items, and the legacy `user-feedback` endpoint, as feedback issues with their screenshots. They show up in a new User Feedback page with an inbox, resolved and spam view, and in the event page. A `new_feedback` alert type, feedback endpoints in the API and the generated client, and MCP tools to list feedback and fetch screenshots as images come with them. Bumps `rustls-webpki` for RUSTSEC-2026-0381, -0382 and -0383.

## 0.19.1

### Patch Changes

- [`168388a`](https://github.com/rustrak/rustrak/commit/168388ac445de2a7b2d9d73babeb70fe0ea5379d) Thanks [@AbianS](https://github.com/AbianS)! - Serve the subset of Sentry's API that GitLab's Error Tracking reads, so a GitLab project can list, open, resolve, ignore and reopen Rustrak issues and jump back to the dashboard. Issues now carry a numeric id, unique across projects, next to the existing UUID, and a deleted issue's id is never reused. `@rustrak/mcp` is no longer published; its replacement, MCP served by the server at `/mcp`, has shipped since 0.19.0.

## 0.19.0

### Minor Changes

- [`fe59a31`](https://github.com/rustrak/rustrak/commit/fe59a316a70e01ce99e42a52535cd069c4e2882e) Thanks [@AbianS](https://github.com/AbianS)! - The MCP server now ships inside Rustrak at `/mcp`, off until an instance admin turns it on in Settings → AI assistants (MCP). Assistants connect with an API token, or sign in through OAuth 2.1 with PKCE, which lets web assistants such as claude.ai and ChatGPT connect without a token. `@rustrak/mcp` is deprecated in favour of it. `@rustrak/client` is now generated from `openapi.json`: every method takes one `{ path, query, body }` object and several methods and types are renamed (breaking). Logs and spans accept RFC 3339 timestamps, so sentry-go logs are no longer dropped. Dashboard time charts no longer clip their first and last bars, and model ids stay on one line (@rookbreezy).

## 0.18.1

### Patch Changes

- [`be5a954`](https://github.com/rustrak/rustrak/commit/be5a954927c787eac7e596c93a6bd38edb909504) Thanks [@AbianS](https://github.com/AbianS)! - The storage page loads on large instances again. Its figures come from one read of the database, shared by the page's requests and kept for five minutes or until a cleanup, and the page shows its header and actions at once while each panel fills in on its own.

## 0.18.0

### Minor Changes

- [`5ff519f`](https://github.com/rustrak/rustrak/commit/5ff519f6ef4c7f4c81e51c33b7a63406df5f9f3f) Thanks [@AbianS](https://github.com/AbianS)! - Crons: Sentry-compatible cron monitors that open an issue when a job is missed, fails or runs too long, from SDK check-ins or plain HTTP. Storage retention: keep each kind of data for a set period, per project if needed, with a daily or weekly cleanup and a Storage page that shows what it holds and what the next run frees. Custom headers on webhook integrations. Schedule previews in the API, client and MCP.

## 0.17.0

### Minor Changes

- [`c655616`](https://github.com/rustrak/rustrak/commit/c6556160a5ce0285b9d99ad46130840ae6a570eb) Thanks [@AbianS](https://github.com/AbianS)! - GitHub integration. Rustrak creates its own private GitHub App for your server, then each project picks a repository. Stack frames link to their line on GitHub, issues create or link GitHub issues and keep status, comments and assignees in sync both ways, `Fixes WEB-12` in a commit resolves the issue, issues list suspect commits and their CODEOWNERS, and new errors can open GitHub issues automatically. Alert rules gain filters by level, environment and minimum events, and a New Issue rule fires once per issue. The access log shows the client's address behind a reverse proxy instead of the proxy's (@janatjak).

## 0.16.4

### Patch Changes

- [`1ce9fc7`](https://github.com/rustrak/rustrak/commit/1ce9fc73677c4d36a36da606b8cf9e789d0d272c) Thanks [@AbianS](https://github.com/AbianS)! - Source maps uploaded by the Sentry SDK v11 bundler plugins now work. The chunk-upload capability advertises `compression`, which the `sentry` npm uploader requires before it sends any chunk (@chrisedington). Index (sectioned) source maps, which that uploader sends unflattened and Next.js with Turbopack writes for nearly every chunk, now resolve inside the section that holds the frame, including maps already stored (@chrisedington). Re-uploading a source map for the same debug_id replaces the previous one, as in Sentry. Dependencies updated, including rustls 0.23.46 for RUSTSEC-2026-0346 through RUSTSEC-2026-0349.

## 0.16.3

### Patch Changes

- [`f4b809d`](https://github.com/rustrak/rustrak/commit/f4b809d8955f2eec13d56ecb7d65301f5ca17c9d) Thanks [@AbianS](https://github.com/AbianS)! - Stop PostgreSQL 500s on ingest. NUL characters are stripped from payloads, string fields are cut to their column length as Relay does, events, transactions, spans and breadcrumbs from before 1970 are dropped, out-of-range timestamps read as missing, and unknown `level` values fall back to the default. Spans are written with multi-row INSERTs, so a 1,000-span transaction takes 4 round trips instead of 1,000. Telemetry measures ingest latency from when the body has arrived and counts database errors by code.

## 0.16.2

### Patch Changes

- [`823f881`](https://github.com/rustrak/rustrak/commit/823f8811932683a2daf5a4a457ecb829c654d2d7) Thanks [@AbianS](https://github.com/AbianS)! - Sessions with the protocol 1.6.0 `unhandled` status, sent by the JavaScript SDKs since 11.x, are now accepted and counted as errored instead of crashed (@edsonmartins). Unknown session statuses count as errored instead of dropping the session, matching Relay. Session counts are no longer flushed on the request path, which deadlocked on PostgreSQL and answered the SDK with a 500; buffered counts are still persisted on graceful shutdown. Healthy session counts are clamped at zero like Sentry.

## 0.16.1

### Patch Changes

- [`0fd47e8`](https://github.com/rustrak/rustrak/commit/0fd47e8f7142da3d89a7cd7e2fa079cb3aa59b9c) Thanks [@AbianS](https://github.com/AbianS)! - Storage stats and the cleanup preview estimate span counts from a random sample of 1,000 transactions per project instead of counting the spans table, which took over a minute on large instances. Estimated counts are marked with ≈ in the dashboard.

## 0.16.0

### Minor Changes

- [`c472b6f`](https://github.com/rustrak/rustrak/commit/c472b6fcd5fdcd8682c04323d64d4772a20ad5c4) Thanks [@AbianS](https://github.com/AbianS)! - Add an opt-in Prometheus `/metrics` endpoint (`RUSTRAK_METRICS=on`) (@WahidinAji). Bulk-delete issues by state filter (`open`, `resolved`, `muted`, `all`) through the API, the client and MCP (@WahidinAji). Storage cleanups now run in the background in small batches: `POST /api/storage/cleanup` answers `202` with a job, `GET /api/storage/cleanup/status` follows it, and `client.storage.executeCleanup()` returns a `CleanupStatus` instead of counts. The storage page estimates per-project size from a sample so it stays fast on large instances. The integrations page links back to the alert settings you came from (@WahidinAji).

## 0.15.2

### Patch Changes

- [`543ee30`](https://github.com/rustrak/rustrak/commit/543ee30f75add5a555accfac8dadfcc6597c80e7) Thanks [@AbianS](https://github.com/AbianS)! - Users can change their password from account settings, through `POST /auth/me/password` and `auth.changePassword()` in `@rustrak/client`. An alert rule with a zero or negative cooldown now fires every time, and the cooldown is checked against the rule's current value (@jav-ed).

## 0.15.1

### Patch Changes

- [`e9d9dc5`](https://github.com/rustrak/rustrak/commit/e9d9dc51494b62933f3f4b8a2b38f09e1c41f8f4) Thanks [@AbianS](https://github.com/AbianS)! - Sign in through any OpenID Connect provider, configured with `OIDC_*` and off by default; linking an existing account asks for its password once (@GhaziBenDahmane). Resolve an event by the ID a Sentry SDK returned, through `GET /api/projects/{id}/events/sentry/{event_id}` and `events.getBySentryId` in the client (@jav-ed). Quotas are enforced exactly in fixed minute and hour windows, 429s carry `X-Sentry-Rate-Limits`, the default limits are raised, a project can set lower limits of its own, and dropped events are counted per project. The account page gains a timezone picker, breadcrumb timestamps are read with Relay's grammar, and `docker-compose.yml` runs one SQLite container with PostgreSQL moved to `docker-compose.postgres.yml`.

## 0.15.0

### Minor Changes

- [#327](https://github.com/rustrak/rustrak/pull/327) [`46163c8`](https://github.com/rustrak/rustrak/commit/46163c87ca9d0c0364c4c8bc302e313955560a27) Thanks [@AbianS](https://github.com/AbianS)! - The server serves the dashboard. `apps/webview-ui` (Next.js) is replaced by `apps/dashboard`, a Vite and TanStack Router SPA compiled to static files that the same Actix process hands out at `/`, so one container answers the page and the API on one origin: the session cookie is first-party and no CORS applies to the dashboard. The sign-in page moves from `/auth/login` to `/login`, since `/auth` is the API's namespace; every other address is unchanged. `RUSTRAK_DASHBOARD_DIR` says where the build is (default `./static`) and `RUSTRAK_DASHBOARD=off` keeps a built image API-only; an image built without a dashboard serves the API as before. `rustrak/rustrak-ui` continues as nginx in front of the same bundle, proxying `/api`, `/auth`, `/health`, `/docs` and `/api-docs` to `RUSTRAK_API_URL` for a dashboard hosted away from its server: ~30 MB, under 15 MB idle, trailing slashes dropped and a path refused at start, and the server's certificate verified on an https upstream. The `ui` service leaves `docker-compose.yml` by default and comes back under the `ui` profile. The version check runs in the browser against the release feed rather than in a server process. No schema change.

### Patch Changes

- [#333](https://github.com/rustrak/rustrak/pull/333) [`036c0f0`](https://github.com/rustrak/rustrak/commit/036c0f02bc977f5e152d688d3817a2b152d43754) Thanks [@AbianS](https://github.com/AbianS)! - The server sends one anonymous heartbeat every six hours: version, platform, database backend, memory over the window, blurred counts of projects, users and last-day volume, and health counters since the previous report (ingests accepted and rejected by reason, ingest latency percentiles, digest outcomes, 5xx per route pattern, failed alert deliveries per provider, panics per source location). Never IPs, hostnames, URLs, names, DSNs, payloads, messages or paths. The instance id is a random UUID stored in a new `installation.telemetry_id` column. `RUSTRAK_TELEMETRY=off` or `DO_NOT_TRACK=1` sends nothing; a value that is neither on nor off refuses to start. The first report leaves ten minutes after startup, the startup log says which state it is in, and `GET /api/telemetry/preview` (admin) returns the exact document that would be sent, whether telemetry is on or off. The key is compiled in from a BuildKit secret in the published images; a binary built without it has telemetry off and says so.

- [#333](https://github.com/rustrak/rustrak/pull/333) [`ba439b8`](https://github.com/rustrak/rustrak/commit/ba439b8493bd60c67d48a7105deb4c035ae5ecd4) Thanks [@AbianS](https://github.com/AbianS)! - The server uses mimalloc as its global allocator. glibc keeps one malloc arena per thread and never returns one once its thread exits, and the blocking pool retires threads on every burst, so resident memory climbed to the arena limit and stayed there: 700 MB at one event per second in production, 2 GB under a source-map-heavy burst. The same load now peaks around 520 MB and returns to 150 MB idle. Source maps are parsed once per event instead of once per frame, and the parsed form is kept across events in an LRU cache bounded by `SOURCEMAP_CACHE_MB` (default 64), keyed by file content so a re-upload never serves a stale parse. Concurrent misses on the same map wait for one load instead of repeating it, and a map larger than the whole budget logs a warning naming the variable to raise. The `debug_id` lookup still runs per event, so a deleted map stops resolving at once. A burst that took about five minutes to digest now takes under ten seconds. `docker-publish.yml` can be re-run for an existing tag through `workflow_dispatch`, skipping npm versions already on the registry, and builds the dashboard through turbo so `@rustrak/client` is compiled first.

- [#341](https://github.com/rustrak/rustrak/pull/341) [`dbacefd`](https://github.com/rustrak/rustrak/commit/dbacefdc70410edee83c1a2344d42bd21738c7c0) Thanks [@AbianS](https://github.com/AbianS)! - Issue links in alert notifications point at the server by default. Without `DASHBOARD_URL` they used `http://localhost:3000`, the address of a dashboard container 0.15 no longer needs, so a fresh install sent links nobody could open. The server now takes `DASHBOARD_URL` if set, then `PUBLIC_URL`, then its bind address, resolved once at startup and normalised the way `PUBLIC_URL` is. `DASHBOARD_URL` is only needed for a dashboard served from another host.
  
  Sign-in treats the email address case-insensitively (@edideaur). New accounts and invitations store it trimmed and lowercased, and an account created before this change with capitals in its address still signs in with any casing.
  
  The server image declares a single volume, `/data`. It used to declare `/data/sourcemaps` as a second one, so `docker run -v rustrak_data:/data` kept uploaded source maps in an unnamed volume that a container created from a new image did not see. Source maps now live in `rustrak_data` by default, and a volume mounted at `/data/sourcemaps` or `SOURCEMAP_STORAGE_PATH` works as before. Accepting an invitation for an address that already has an account, in any casing, is refused instead of creating a second account.

## 0.15.0-rc.3

### Patch Changes

- [#341](https://github.com/rustrak/rustrak/pull/341) [`dbacefd`](https://github.com/rustrak/rustrak/commit/dbacefdc70410edee83c1a2344d42bd21738c7c0) Thanks [@AbianS](https://github.com/AbianS)! - Issue links in alert notifications point at the server by default. Without `DASHBOARD_URL` they used `http://localhost:3000`, the address of a dashboard container 0.15 no longer needs, so a fresh install sent links nobody could open. The server now takes `DASHBOARD_URL` if set, then `PUBLIC_URL`, then its bind address, resolved once at startup and normalised the way `PUBLIC_URL` is. `DASHBOARD_URL` is only needed for a dashboard served from another host.
  
  Sign-in treats the email address case-insensitively (@edideaur). New accounts and invitations store it trimmed and lowercased, and an account created before this change with capitals in its address still signs in with any casing.
  
  The server image declares a single volume, `/data`. It used to declare `/data/sourcemaps` as a second one, so `docker run -v rustrak_data:/data` kept uploaded source maps in an unnamed volume that a container created from a new image did not see. Source maps now live in `rustrak_data` by default, and a volume mounted at `/data/sourcemaps` or `SOURCEMAP_STORAGE_PATH` works as before. Accepting an invitation for an address that already has an account, in any casing, is refused instead of creating a second account.

## 0.15.0-rc.2

### Patch Changes

- [`036c0f0`](https://github.com/rustrak/rustrak/commit/036c0f02bc977f5e152d688d3817a2b152d43754) Thanks [@AbianS](https://github.com/AbianS)! - The server sends one anonymous heartbeat every six hours: version, platform, database backend, memory over the window, blurred counts of projects, users and last-day volume, and health counters since the previous report (ingests accepted and rejected by reason, ingest latency percentiles, digest outcomes, 5xx per route pattern, failed alert deliveries per provider, panics per source location). Never IPs, hostnames, URLs, names, DSNs, payloads, messages or paths. The instance id is a random UUID stored in a new `installation.telemetry_id` column. `RUSTRAK_TELEMETRY=off` or `DO_NOT_TRACK=1` sends nothing; a value that is neither on nor off refuses to start. The first report leaves ten minutes after startup, the startup log says which state it is in, and `GET /api/telemetry/preview` (admin) returns the exact document that would be sent, whether telemetry is on or off. The key is compiled in from a BuildKit secret in the published images; a binary built without it has telemetry off and says so.

## 0.15.0-rc.1

### Patch Changes

- [`ba439b8`](https://github.com/rustrak/rustrak/commit/ba439b8493bd60c67d48a7105deb4c035ae5ecd4) Thanks [@AbianS](https://github.com/AbianS)! - The server uses mimalloc as its global allocator. glibc keeps one malloc arena per thread and never returns one once its thread exits, and the blocking pool retires threads on every burst, so resident memory climbed to the arena limit and stayed there: 700 MB at one event per second in production, 2 GB under a source-map-heavy burst. The same load now peaks around 520 MB and returns to 150 MB idle. Source maps are parsed once per event instead of once per frame, and the parsed form is kept across events in an LRU cache bounded by `SOURCEMAP_CACHE_MB` (default 64), keyed by file content so a re-upload never serves a stale parse. Concurrent misses on the same map wait for one load instead of repeating it, and a map larger than the whole budget logs a warning naming the variable to raise. The `debug_id` lookup still runs per event, so a deleted map stops resolving at once. A burst that took about five minutes to digest now takes under ten seconds. `docker-publish.yml` can be re-run for an existing tag through `workflow_dispatch`, skipping npm versions already on the registry, and builds the dashboard through turbo so `@rustrak/client` is compiled first.

## 0.15.0-rc.0

### Minor Changes

- [`46163c8`](https://github.com/rustrak/rustrak/commit/46163c87ca9d0c0364c4c8bc302e313955560a27) Thanks [@AbianS](https://github.com/AbianS)! - The server serves the dashboard. `apps/webview-ui` (Next.js) is replaced by `apps/dashboard`, a Vite and TanStack Router SPA compiled to static files that the same Actix process hands out at `/`, so one container answers the page and the API on one origin: the session cookie is first-party and no CORS applies to the dashboard. The sign-in page moves from `/auth/login` to `/login`, since `/auth` is the API's namespace; every other address is unchanged. `RUSTRAK_DASHBOARD_DIR` says where the build is (default `./static`) and `RUSTRAK_DASHBOARD=off` keeps a built image API-only; an image built without a dashboard serves the API as before. `rustrak/rustrak-ui` continues as nginx in front of the same bundle, proxying `/api`, `/auth`, `/health`, `/docs` and `/api-docs` to `RUSTRAK_API_URL` for a dashboard hosted away from its server: ~30 MB, under 15 MB idle, trailing slashes dropped and a path refused at start, and the server's certificate verified on an https upstream. The `ui` service leaves `docker-compose.yml` by default and comes back under the `ui` profile. The version check runs in the browser against the release feed rather than in a server process. No schema change.

## 0.14.14

### Patch Changes

- [`1392c19`](https://github.com/rustrak/rustrak/commit/1392c19442217e78b7fd4aa6482607d456d2a5ad) Thanks [@AbianS](https://github.com/AbianS)! - Ingest and digest run on less memory and CPU and get through a burst faster, with the durability contract and the envelope wire contract unchanged. A digest task waiting for a processing slot no longer carries its whole state machine, so a queue of thousands of events costs a few hundred bytes each instead of several kilobytes: peak RSS during a 20k-event burst drops from ~195 MB to ~53 MB. The recovery worker skips events a task in this process already owns, which under load had it re-reading and re-digesting the live queue. The pending-file store is one blocking-pool round trip instead of nine `tokio::fs` hops, and every digest issues fewer statements: project and installation rows read once, grouping and issue in one JOIN, no `RETURNING *` of the event payload, platform inference skipped once set, and rate-limit window counts served by the `(project_id, digested_at)` index. On SQLite, digests take turns at the write lock in process instead of through the busy handler, and durability checkpoints are batched on a background queue. Measured on a 4-core box against SQLite (20k events, 32 connections): ingest ~2.3k → ~5k req/s with p99 27 ms → 12 ms, digest ~510 → ~1000 events/s, server CPU 56 s → 31 s. rustls is bumped to 0.23.45 for RUSTSEC-2026-0285.

## 0.14.13

### Patch Changes

- [`6e188ec`](https://github.com/rustrak/rustrak/commit/6e188ec24e0bed675e06070d9e73855e10a9f231) Thanks [@AbianS](https://github.com/AbianS)! - Custom Webhook integration: a fourth alert channel that POSTs a body rendered from a user-written JSON template, so a WeCom, DingTalk, Feishu or any other bot with its own message schema can be fed without Rustrak carrying an integration per service (@LiJoeAllen). Template values are escaped for where they sit, inside a string or as a JSON value, so a quote in an issue title can no longer break the body. Rendering is bounded and a template that fails against the sample payload is refused at save time. The dashboard editor offers field pills, autocompletion, inline diagnostics, eight presets and a live preview served by the same renderer that delivers. Test results now carry the endpoint's response body, since delivery is judged by HTTP status alone and a bot that refuses a message still answers 200. The API client gains `previewTemplate` and the MCP server gains `create_alert_channel`, `update_alert_channel` and `preview_alert_template`. All notification dispatchers share one HTTP client. Dependencies updated, including argon2 0.6 with existing password hashes still verifying.

## 0.14.12

### Patch Changes

- [`f3457f8`](https://github.com/rustrak/rustrak/commit/f3457f83049ce99f5ec14d79a8f952d287534723) Thanks [@AbianS](https://github.com/AbianS)! - The dashboard image pins its bind address to `0.0.0.0`, so a reverse proxy on the same Docker network reaches the container on port 3000 with nothing published to the host (@andeerc). The Compose files never forward `HOSTNAME` or `HOST` from the ambient environment, which used to hand the dashboard a container id it could not bind to, and their port mappings carry defaults so the files run without an `.env`.

  Timestamps on transaction-embedded spans are parsed the way Relay parses them, whether the SDK sends epoch seconds or an RFC3339 string (@alydharshi). A string with no offset is read as UTC instead of the reader's local time, sub-millisecond precision survives so short spans no longer render with a negative duration, and impossible values such as hour 24 or February 30th are rejected rather than rolled forward a day.

## 0.14.11

### Patch Changes

- [`1f69815`](https://github.com/rustrak/rustrak/commit/1f69815ea1192b3f71d552b7419b6cebf8236fdc) Thanks [@AbianS](https://github.com/AbianS)! - Issue grouping reaches Sentry parity: `logentry.formatted` is read for the
  issue title while grouping stays on the message template, messages are
  parameterized before grouping, the exception-tree walk is depth-bounded and
  cycle-safe, issues group by every exception in the chain and follow their
  latest event's title, level and culprit, and the previous grouping key is
  frozen as a fallback so existing issues migrate instead of forking.

## 0.14.10

### Patch Changes

- [`d276e32`](https://github.com/rustrak/rustrak/commit/d276e321b04b31b344d8c775223de8e694be3a6d) Thanks [@AbianS](https://github.com/AbianS)! - The server now validates `SESSION_SECRET_KEY` before it opens the database. A
  secret shorter than the 64 bytes the cookie key needs used to panic deep in
  startup, after migrations had run and the workers were up; it now stops the
  process immediately with a message naming the length it received and the
  command that produces a valid one. `SecurityConfig` also carries a hand-written
  `Debug` so the secret cannot reach a log line.

  Alongside it, five fixes in the dashboard and the design system: webhook and
  Slack URLs are parsed rather than prefix-matched, so `https://` alone no longer
  saves; Enter and Space on a waterfall collapse chevron expand the span instead
  of selecting the row; a span whose reported end precedes the view window no
  longer draws a negative-width bar; the toast progress value is normalized once,
  so a caller reporting past the maximum no longer announces a number the bar
  contradicts; and the data-table column header gives press feedback again.

  Biome now enforces a cognitive complexity limit across the workspace, and the
  28 violations were cleared by extracting the logic they held into tested
  modules. CI, CodeQL, cargo-deny and CodeRabbit run on pull requests to any base
  branch, not only `main`.

## 0.14.9

### Patch Changes

- [`a3633d1`](https://github.com/rustrak/rustrak/commit/a3633d1f1457cdb8b791e579cfa7d1967d0a67f4) Thanks [@AbianS](https://github.com/AbianS)! - Fix event grouping when an SDK sends an empty `fingerprint` array. sentry-ruby always sends `"fingerprint": []`, and a fingerprint whose elements Relay drops (null, arrays, objects) also ends up empty. Both cases produced an empty grouping key, collapsing every error in the project into a single issue. An empty fingerprint now means "no custom fingerprint" and falls back to default grouping, matching Sentry.

## 0.14.8

### Patch Changes

- [`93a6882`](https://github.com/rustrak/rustrak/commit/93a6882a41dbaaf977742394c4d0601872f459fa) Thanks [@AbianS](https://github.com/AbianS)! - Zero-copy ingest. The envelope body is parsed in place and item payloads are handed out as slices of the single request allocation instead of a copy per item, with a size-aware heuristic that detaches a small payload rather than pinning a large envelope behind it. Event validation walks the JSON without building a `serde_json::Value` tree, the digest drops the raw file contents once the tree is parsed, and the event list query selects its columns instead of loading and parsing the full `data` blob per row only to discard it. (@reneleonhardt)

  Peak memory under bursts is bounded. Spawned digest tasks pass through a gate of 16, so a burst queues holding only its metadata instead of one full payload plus its parsed working set each. Envelopes are capped at 1024 items and log and span containers at 1024 entries. The HTTP request path never waits on the gate. (@reneleonhardt)

  `zstd` is accepted as a Content-Encoding, and chained encodings are decoded in reverse application order. The header is validated for ASCII and malformed token lists, `identity` is a no-op, coding names are matched case-insensitively, gzip reads multi-member streams, deflate tries zlib-wrapped and then raw, and every codec enforces the 100MB decompressed ceiling while decoding rather than after. (@reneleonhardt)

  Pending event records are written durably in a stream: base64 is encoded in 48KB chunks straight into a buffered writer, so storing an event no longer materialises a whole second copy of the payload as an encoded string. The temporary file is opened with `create_new`, a malformed record is quarantined by hard link before the atomic rename so a crash cannot leave recovery with neither the old record nor the new one, and the parent directory is synced after publishing. The ingest directory is created once at startup. (@reneleonhardt)

## 0.14.7

### Patch Changes

- [`ecb587d`](https://github.com/rustrak/rustrak/commit/ecb587dfa84f21b2e286af20c498eed2d7715879) Thanks [@AbianS](https://github.com/AbianS)! - Hardens the whole write path so nothing acknowledged is lost. Direct transaction, span, log and session items now commit before the ingest endpoint returns, replayed items are deduplicated by protocol identity, and SQLite keeps event files queued until a full WAL checkpoint covers the digest. Alert delivery leases rows atomically and dispatches off the digest path, so an unreachable webhook no longer stalls ingestion and no alert is sent twice. Source map assembly tracks chunk ownership and stops stranding jobs on shared or terminally failed chunks. A malformed item is now dropped with a 200 instead of failing its whole envelope, matching Relay. `GET /health/version` requires authentication: unauthenticated monitoring of that endpoint now gets a 401, while `/health` and `/health/ready` stay open. The dashboard adds Romanian, French and Spanish. Most of the durability work is by @reneleonhardt, the new locales by @edideaur.

## 0.14.6

### Patch Changes

- [`75b09f0`](https://github.com/rustrak/rustrak/commit/75b09f0fb8af90ddd95e5c23018623ccd8a1e910) Thanks [@AbianS](https://github.com/AbianS)! - Fix the dashboard Docker image crash-looping on startup. Next.js 16.3.1 ships @swc/helpers 0.5.23, whose `module-sync` exports condition makes `require()` on Node >= 22.10 resolve to `esm/` files that the standalone output trace never includes. Pin `next>@swc/helpers` to 0.5.15 until Next traces the `esm/` directory (vercel/next.js#93852).

- [`75b09f0`](https://github.com/rustrak/rustrak/commit/75b09f0fb8af90ddd95e5c23018623ccd8a1e910) Thanks [@AbianS](https://github.com/AbianS)! - Fix the agent trace waterfall growing past the viewport when a span label is very long, pushing the span detail panel out of view. The waterfall pane now shrinks and truncates instead.

## 0.14.5

### Patch Changes

- [`28593c2`](https://github.com/rustrak/rustrak/commit/28593c2e387046ac7cdd55477ea4975fe05b08a5) Thanks [@AbianS](https://github.com/AbianS)! - Hermes and Metro source maps are now symbolicated: maps carrying `x_facebook_sources` are parsed as Hermes instead of being rejected, and original function names are resolved from the Hermes scope data (@roberteggl). The chunk upload flow answers `sentry-cli --wait` correctly: assemble always returns HTTP 200 and carries the state in the body (@roberteggl), and a poll after the assembly job finished is answered from the job rather than from chunk rows the worker already consumed.

  SQLite writes survive contention. A digest whose write transaction hits a busy lock retries the whole transaction with backoff instead of dropping the event (@reneleonhardt), and grouping, issue, event and the project counter now commit or roll back together. WAL runs with `synchronous=NORMAL`, which removes one disk flush per commit (@reneleonhardt), while `busy_timeout` stays at 5s so every writer without a retry loop keeps its tolerance.

  Also: 18 dependencies updated across the workspace, all pinned exact.

## 0.14.4

### Patch Changes

- [`d8a8d92`](https://github.com/rustrak/rustrak/commit/d8a8d92c1f1942d35430cd897ceaf74958b81810) Thanks [@AbianS](https://github.com/AbianS)! - Agent traces gain a span detail panel and the agents dashboard gains numbers. A new `GET /api/projects/{id}/spans/{span_id}` returns a span with its full attribute bag (prompts, responses, tool arguments and results, system instructions, tool definitions), normalizing the two on-disk shapes of `spans.data` so callers see one flat shape. The trace page splits into a waterfall beside a details panel, with the selected span in the URL so it is server-rendered and shareable, opening on the first LLM call. Token accounting reconciles the two provider conventions for whether input includes cached tokens, and warns when the parts miss the reported total.

  The dashboard adds `/agents/summary`, `/agents/models`, `/agents/tools/stats` and `/agents/environments`, surfaced as a totals row and per-model and per-tool tables, with window and environment filters held in the URL. Cached-input and reasoning-output token counts are now stored, read under both attribute spellings.

  Fixes: platform, release and environment are stamped on transaction-embedded spans and on the promoted agent root, which previously read NULL and made an environment filter drop every agent run; the waterfall collapse control is no longer an interactive element nested inside another; v2 attributes whose declared type contradicts their value are dropped as Relay does; and three endpoints stopped publishing a `limit` parameter they ignore.

## 0.14.3

### Patch Changes

- [`612ae3f`](https://github.com/rustrak/rustrak/commit/612ae3fe5edf0592a8829ea3f6e3bcca46ea577a) Thanks [@AbianS](https://github.com/AbianS)! - The dashboard is internationalized and ships English and Chinese (@LiJoeAllen). Language is picked in `/settings/account` and stored on the user account rather than in a cookie, so it follows the reader to another browser; before a choice is made it follows `Accept-Language`. Timezone moves onto the account the same way, adopting the browser's zone once when unset. Dates and numbers now format in the reader's locale everywhere, and `date-fns` is gone. The server gains nullable `language` and `timezone` columns on the user and accepts either through `PATCH /auth/me`.

## 0.14.2

### Patch Changes

- [`a0c15fd`](https://github.com/rustrak/rustrak/commit/a0c15fd87222666f11b366afde7dea0f88a12bb4) Thanks [@AbianS](https://github.com/AbianS)! - Every list in the dashboard drew its own table. A shared DataTable on TanStack
  Table v9 now backs issues, logs, tokens, alert rules, project members and team
  members, so a header and its cells read one column declaration instead of a
  hand-applied width map that had already drifted apart once. Batch actions move
  inside the header row rather than pushing the table down, and a clickable row
  is a real tab stop with Enter, Space and a focus ring.

  A 5xx no longer puts the error's own `Display` on the wire. `AppError::Database`
  rendered the constraint, table and column of the failed query, and
  `AppError::Internal` interpolated whatever internal text its call site had to
  hand; both are replaced by a fixed message, and the detail goes to a log line
  keyed by an incident id carried in the body and in the `X-Rustrak-Incident`
  header. `@rustrak/client` surfaces it as `incidentId` on `server_error`, omitted
  entirely when the response carries none.

  The MCP handshake advertised a hardcoded `0.1.0` while the package was at
  0.14.1. It now derives the version from `package.json`, which the fixed group
  already bumps on every release.

  Dependencies updated to their latest exact versions across the monorepo.

## 0.14.1

### Patch Changes

- [`ffa22c4`](https://github.com/rustrak/rustrak/commit/ffa22c4c0cd52fe5ab9cb9ba04dcd6b3e0677447) Thanks [@AbianS](https://github.com/AbianS)! - The bolt icon is replaced by the Rustrak wordmark across the dashboard: header, login, invitation, About card, update banner and the failure screens. The mark is placed as outlined SVG rather than typed, so it no longer depends on the browser resolving a font, and the app icons move to a square poster asset for the 1:1 slots. The README is rewritten around what Rustrak actually does, the LICENSE ships the full GPL-3.0 text, and the generated "chore: version packages" PR is no longer picked up by CI or by the AI reviewers.

## 0.14.0

### Minor Changes

- [`cb62882`](https://github.com/rustrak/rustrak/commit/cb62882c84e421e3d9070a75693e1f6be709cb66) Thanks [@AbianS](https://github.com/AbianS)! - `@rustrak/client` no longer throws. Every resource method returns `Result<T, RustrakError>`, a plain discriminated union that survives `structuredClone` and therefore React's server/client boundary, and the nine error classes collapse into one union keyed on `kind`. 5xx bodies are redacted inside the client, so no consumer can leak a server message by accident. Breaking for anyone calling the client directly.

  The server now names the offending field as data: `ErrorDetail` carries an optional `fields` array of `{field, code, message?}` on both 400 and 409, so a form can mark the input that was rejected instead of matching English prose.

  The dashboard gains a command bar built on cmdk, with a project preview column and word-boundary scoring (@bobbymannino), and real failure screens: a full-viewport `ErrorScreen` for the routes with no chrome, plus the app's first custom 404.

  Internally `webview-ui` is now sliced by domain with a portable core, and both apps sit behind the CI quality gate.

## 0.13.0

### Minor Changes

- [`853a5c1`](https://github.com/rustrak/rustrak/commit/853a5c14f3464989f6098738587d865a7c05a234) Thanks [@AbianS](https://github.com/AbianS)! - Project creation becomes a full page with a searchable platform grid and per-platform SDK setup snippets, and projects can now be created with an explicit platform and slug. The projects list gains per-row stats: events, new issues, open and fatal counts, and a sparkline of active issues, all attached in two queries per page and only when `?stats_period=` is passed.

## 0.12.3

### Patch Changes

- [`cf45301`](https://github.com/rustrak/rustrak/commit/cf4530150429667aca20577dfa48fc62d4d5317a) Thanks [@AbianS](https://github.com/AbianS)! - Rebuild the project overview as a bento dashboard, backed by two new project-level stats endpoints (`GET /api/projects/{id}/events/stats` for error volume bucketed by severity, and `GET /api/projects/{id}/stats/summary` for events, new issues and open issues against the preceding window). The overview gains a period filter held in the URL, per-tile Suspense streaming, and a chart palette validated for contrast and colorblind separation.

  Releases now render as a paginated table matching Issues, Logs, Performance and Agents. `GET /api/projects/{id}/sessions/stats` accepts `page`/`per_page` and returns an `OffsetPaginatedResponse<ReleaseHealthRow>` instead of a bare array; `sessions.stats()` in `@rustrak/client` takes an options object instead of positional arguments, and `releaseHealthSchema` and the `ReleaseHealth` array type are removed.

  `@rustrak/mcp` exposes the new stats endpoints as `get_error_volume` and `get_project_stats`.

## 0.12.2

### Patch Changes

- [#207](https://github.com/rustrak/rustrak/pull/207) [`17e17ac`](https://github.com/rustrak/rustrak/commit/17e17ac404cd1dab51edb3ef385defdf4c223813) Thanks [@AbianS](https://github.com/AbianS)! - The dashboard now tells you when a newer Rustrak release is available. A dismissible pill appears at the top of authenticated pages, expanding on hover into the version jump and a link to that release's changelog entry. The check reads a static feed published by the docs site, runs server-side with an hourly cache, and can be turned off entirely with `RUSTRAK_VERSION_CHECK_ENABLED=false`.

## 0.12.1

### Patch Changes

- [#205](https://github.com/rustrak/rustrak/pull/205) [`2211a5e`](https://github.com/rustrak/rustrak/commit/2211a5eb2d35401b82deeb6922c737f6c4c59a32) Thanks [@AbianS](https://github.com/AbianS)! - Fixed the "Send a test" action on email integrations. The recipients typed into the dialog were dropped before reaching the test endpoint, so the test either failed or sent to the integration's configured addresses instead of the ones entered. The test panel also moved out of the dialog footer into its own section, is now visible (disabled) while creating an integration, and validates the parsed recipient list so input of only commas or spaces can no longer be submitted.

## 0.12.0

### Minor Changes

- [`ebcfbbd`](https://github.com/rustrak/rustrak/commit/ebcfbbd3c5fccca6204549cfbd09087a2967f15c) Thanks [@AbianS](https://github.com/AbianS)! - Project configuration moves out of modal dialogs into dedicated settings routes, with a new Client Keys page for SDK onboarding. Projects can now have their platform set manually instead of relying only on auto-detection, exposed through the server, `@rustrak/client`, and a searchable picker in the dashboard covering the full Sentry platform list.

## 0.11.1

### Patch Changes

- [`c6d7eee`](https://github.com/rustrak/rustrak/commit/c6d7eee6b61da252fd4195f1c6f5fbc90248f0ae) Thanks [@AbianS](https://github.com/AbianS)! - Fix events.digest_order collision after retention purge that could silently drop events. Retention cleanup decremented the digested_event_count counter used to derive new digest_order values, letting it collide with a surviving event's row. Removed events.digest_order entirely — events now paginate within an issue on a (timestamp, id) keyset, matching Sentry's own per-group event ordering.

## 0.11.0

### Minor Changes

- [#194](https://github.com/rustrak/rustrak/pull/194) [`9a8b1bb`](https://github.com/rustrak/rustrak/commit/9a8b1bb34c815a6d2ffe23129f42a9cae2f5dc9b) Thanks [@AbianS](https://github.com/AbianS)! - ## Sentry Releases API

  Server implements `POST`/`PUT .../releases/...`, the endpoints `sentry-cli` and the Sentry JS bundler plugins (Next.js, SvelteKit, Nuxt, Remix) call on every build to create and finalize a release. Previously these 404'd, showing up in every build log for most self-hosted JS users. Adds a `releases` table (`project_id` + `version`, unique) backing the new endpoints.

  Regression clearing for issues resolved "in the next release" now compares real release creation dates instead of a string-inequality check, and runs automatically whenever a release is created — matching Sentry's own behavior of clearing pending resolutions on release creation.

  ## Removed: `POST /api/projects/{id}/deploys`

  This project-invented endpoint (and `@rustrak/client`'s `createDeploy` / `@rustrak/mcp`'s `record_deploy`) is removed. It existed only as a manual workaround to trigger the regression-clearing logic before release creation could do it automatically — creating a release now has the same effect, matching real Sentry (which has no such endpoint either; Sentry's own Deploy object is unrelated deploy-tracking metadata, not a regression-clearing trigger).

## 0.10.2

### Patch Changes

- [`9c49900`](https://github.com/rustrak/rustrak/commit/9c49900024c762044a5be63ae2467646c17d3cc6) Thanks [@AbianS](https://github.com/AbianS)! - Fixed a production migration failure on startup. `20260718000000_agent_perf_indexes` combined two `CREATE INDEX CONCURRENTLY` statements in a single migration file; sending multiple statements together makes Postgres wrap them in an implicit transaction, and `CONCURRENTLY` cannot run inside any transaction block, so the server failed to boot with "CREATE INDEX CONCURRENTLY cannot run inside a transaction block". The migration is now split into two single-statement migrations, one per index, so both can run outside a transaction as intended.

## 0.10.1

### Patch Changes

- [`2beae94`](https://github.com/rustrak/rustrak/commit/2beae943a6ace197c8e029947d973a5c803d5c47) Thanks [@AbianS](https://github.com/AbianS)! - ## Dashboard Query Performance

  Fixed two independent causes of multi-second dashboard queries that saturated the database connection pool on installations with large `spans` and `transactions` tables.

  Agent trace queries scanned the entire spans table. The `gen_ai_*` columns were added to tables already holding millions of rows, and since `ADD COLUMN` does not rewrite the heap, the new column had no planner statistics: Postgres assumed `IS NOT NULL` matched every row and fell back to a sequential scan, taking around 14 seconds even when no AI spans existed at all. Partial indexes now carry the predicate themselves, so the plan no longer depends on column statistics and the fix applies to existing installations without any manual `ANALYZE`.

  Transaction stats streamed every matching row to the application to compute percentiles in memory, over a million values per request on busy projects. Postgres now computes them as ordered-set aggregates in a single round trip, cutting the endpoint from roughly 14 seconds to 300 milliseconds. SQLite keeps the in-memory path, since it has no `percentile_cont`.

## 0.10.0

### Minor Changes

- [`d05105a`](https://github.com/rustrak/rustrak/commit/d05105aec39e7c44bcb459a43b3780377e221a2e) Thanks [@AbianS](https://github.com/AbianS)! - ## AI Agent Monitoring

  New Agents page tracks LLM-instrumented spans from any Sentry SDK: agent runs, duration, models by calls/tokens, tool calls, and a per-trace waterfall. Deliberately ships without a cost/spend estimate, since per-model pricing tables go stale too fast to promise, so Rustrak shows exact token counts instead.

  ## Sentry Spans Protocol v2

  Server now recognizes Spans Protocol v2, the batched wire format real Sentry SDKs (verified against @sentry/node + Vercel AI SDK) actually use for AI-instrumented spans. Previously only the legacy standalone-span format was parsed, so AI Agent Monitoring received no data from real SDKs. Also fixes cache/reasoning token attribute mapping and timestamp validation to match Relay's behavior.

  ## Standalone Span Ingestion

  Server accepts Sentry's standalone "span" envelope item (OTel-style spans without a parent transaction), the prerequisite for AI Agent Monitoring and general span-level querying via `GET /api/projects/{id}/spans`.

  ## Fixes & Docs

  - Source maps guide corrected for project/org resolution behavior and SvelteKit setup added
  - Docs build pinned to zod 4.3.5 to fix a CI-only shallow-clone failure with nextra

## 0.9.2

### Patch Changes

- [`50314dc`](https://github.com/rustrak/rustrak/commit/50314dc42960f5d5ddbd29cbc2d9111b7abfeae9) Thanks [@AbianS](https://github.com/AbianS)! - Added RUSTRAK_LOG_TIMEZONE environment variable for configuring server log timestamp display timezone. Updated dependencies across all packages. Fixed clippy compliance issue in notification service.

## 0.9.1

### Patch Changes

- [`b3a05e9`](https://github.com/rustrak/rustrak/commit/b3a05e979e47669a3ec665bfe0dae4e6bc2eeef3) Thanks [@AbianS](https://github.com/AbianS)! - ## Project Platform Auto-Detection

  Server automatically detects project platform from ingested events and exposes a `platform` field. The web UI renders platform-specific icons using platformicons. Client package now exposes `project.platform` in responses.

  ## Project Overview & Releases

  New project overview page with session trend charts and health score cards. New releases section with release environment cards and release list. Server adds releases and enhanced sessions API endpoints. Client adds releases and sessions resources.

  ## Sentry-Compatible UI Improvements

  Stack trace rendering now matches Sentry's behavior with in-app/system frame grouping, platform-adaptive formatting, and threads section. Breadcrumbs display with expand toggle, category icons, and color coding.

  ## Server Fixes

  Oversized events are now intelligently trimmed instead of being rejected outright. Source map rewriting also applies to thread frames, not just exception stacktraces.

## 0.9.0

### Minor Changes

- [`2686495`](https://github.com/rustrak/rustrak/commit/2686495ee671ef7ebdd319ed643e892c4f766bbf) Thanks [@AbianS](https://github.com/AbianS)! - - New Sentry-compatible issues model with status and priority lifecycle management, bulk operations (list stats, copy-as, packages context), and social features (share, bookmark, assign, snooze)
  - Issues web UI: new issue detail pages, event navigation with breadcrumbs, activity timeline, trend sparklines, collapsible sidebar
  - Token delete confirmation dialog in webview-ui settings
  - Agent-rusty now has access to the full getsentry/sentry monolith source for deeper Sentry compatibility analysis
  - Fixed is_resolved and is_muted shim logic to not interfere with muted/resolved issues
  - Fixed userReportSchema to accept empty-string email
  - Fixed 3 Sentry-compat divergences identified against the monolith source
  - Performance: list_stats now projects only `data->user` instead of full event blob
  - Dependencies updated to latest exact versions

## 0.8.1

### Patch Changes

- [`8406c44`](https://github.com/rustrak/rustrak/commit/8406c44154cbd730bd20a7563e013197b0651c8b) Thanks [@AbianS](https://github.com/AbianS)! - Storage cleanup now supports scoping to specific data types (events, transactions, logs, sessions). The server endpoint accepts optional data-type filter parameters, the MCP tools include `--events`, `--transactions`, `--logs`, and `--sessions` flags, the client forwards the filter options, and the WebView UI provides a data-type selection interface. Also fixes the cleanup success toast to correctly report when no issues were found.

## 0.8.0

### Minor Changes

- [`edad7dc`](https://github.com/rustrak/rustrak/commit/edad7dc0548ab184f708d878c4f8ae5963bbb9f5) Thanks [@AbianS](https://github.com/AbianS)! - Logs ingestion, storage, and retrieval pipeline with full SDK compatibility, including standalone log breadcrumb types. New webview-ui logs page with shadcn Table, sticky header, and dedicated sidebar entry. Client SDK logs resource and MCP list_logs tool added. Docs updated with logs usage guide.

## 0.7.2

### Patch Changes

- [`6286fd4`](https://github.com/rustrak/rustrak/commit/6286fd43b77bd4edd954fbd3254abf77c5dea15c) Thanks [@AbianS](https://github.com/AbianS)! - Added GET /api/tokens/{id} endpoint to reveal full token values. Updated client SDK tokens resource and MCP server tools accordingly. Fixed performance pages to use internal table scroll like the issues page, added password visibility toggle on login form, adapted storage settings layout for mobile, and updated GitHub links from personal to rustrak organization.

## 0.7.1

### Patch Changes

- [`37062b0`](https://github.com/rustrak/rustrak/commit/37062b0186f8d38efd310df986ef157cc57f2675) Thanks [@AbianS](https://github.com/AbianS)! - fix: correct storage counts, robust cleanup, and streamed storage page

## 0.7.0

### Minor Changes

- [`8d4547e`](https://github.com/rustrak/rustrak/commit/8d4547e719c5fd683349e492f3065e792bca5145) Thanks [@AbianS](https://github.com/AbianS)! - Add storage usage tracking and data retention.

  The server now reports storage usage and supports configurable data retention, including manual storage cleanup and source-map garbage collection. A new storage settings page in webview-ui surfaces usage and cleanup controls. The TypeScript client and MCP package gain a storage resource/tool for programmatic access.

  Fixes:

  - SQLite: enable WAL mode and use BEGIN IMMEDIATE for digest writes to prevent dropped events under concurrent writes ([#131](https://github.com/rustrak/rustrak/issues/131), [#141](https://github.com/rustrak/rustrak/issues/141))
  - Support clipboard copying over HTTP, with improved fallback positioning (@WahidinAji, [#146](https://github.com/rustrak/rustrak/issues/146))
  - Correct local PostgreSQL development setup instructions (@WahidinAji, [#147](https://github.com/rustrak/rustrak/issues/147))

## 0.6.2

### Patch Changes

- [`d2642ba`](https://github.com/rustrak/rustrak/commit/d2642baaa51466e4fe79143113bc6c18fe241dba) Thanks [@AbianS](https://github.com/AbianS)! - Dedicated transaction and span processing pipeline added to the server with ingestion flow, migrations, models, and grouped performance UI in webview-ui featuring transaction detail, span waterfall chart, and stats table. Client and MCP packages updated with transaction API resources and tools. Documents performance protocol compatibility gaps vs the Sentry Relay pipeline.

## 0.6.1

### Patch Changes

- [`d0aa064`](https://github.com/rustrak/rustrak/commit/d0aa064b9d84d4ab86209e0d200cea51bf089ee3) Thanks [@AbianS](https://github.com/AbianS)! - Replace cursor-based pagination with offset-based pagination for the transactions API. Fix MCP package declaration output to ensure proper type exports (@jamilahmadzai). Update quinn-proto dependency and address various review feedback across the server, client, and UI packages.

## 0.6.0

### Minor Changes

- [`bd78a7e`](https://github.com/rustrak/rustrak/commit/bd78a7e8608ef6071480ab8563eef932320601de) Thanks [@AbianS](https://github.com/AbianS)! - Transaction ingestion pipeline with processor-pattern architecture, transaction detail endpoint, new performance dashboard UI with sidebar redesign, and client/MCP API wiring to support the new transaction endpoints

## 0.5.2

### Patch Changes

- [`a2b791b`](https://github.com/rustrak/rustrak/commit/a2b791b54e0db5630741c268dc1d14ec93b968cd) Thanks [@AbianS](https://github.com/AbianS)! - Release health period selector: the period parameter is now optional and configurable from the UI via a dropdown (24h, 48h, 7d). Previously the stats endpoint defaulted to 24h with no override. Also updates 35 JS and 11 Rust dependencies, removes 8 unused webview-ui packages, and fixes the Docker Rust base image version.

## 0.5.1

### Patch Changes

- [`ba2cff3`](https://github.com/rustrak/rustrak/commit/ba2cff31b504bd64a2202cd5898f2c5599080320) Thanks [@AbianS](https://github.com/AbianS)! - Fix transaction envelope items being accidentally processed through the error digest pipeline. Performance monitoring transactions are now correctly skipped during error ingestion, matching Sentry Relay's ErrorsProcessor behavior.

## 0.5.0

### Minor Changes

- [`8cf7a09`](https://github.com/rustrak/rustrak/commit/8cf7a09b2fa2006058dfad280cd215caf2aaa585) Thanks [@AbianS](https://github.com/AbianS)! - Session tracking and release health monitoring with full Sentry SDK compatibility, including session lifecycle management, crash-free rate aggregation, and a new release health dashboard. Added a dedicated changelog page to the documentation site. Various fixes for ingest handling of session-only envelopes, UI destructive button variants, Clippy warnings, and CI/release tooling.

## 0.4.1

### Patch Changes

- [#112](https://github.com/rustrak/rustrak/pull/112) [`174f439`](https://github.com/rustrak/rustrak/commit/174f4396749cac04fa2b07e0f90d3a76b67b0bd5) Thanks [@AbianS](https://github.com/AbianS)! - Add `/health/version` endpoint and display server version in About page. Expose version via client SDK and MCP tool.

## 0.4.0

### Minor Changes

- [`837ae98`](https://github.com/rustrak/rustrak/commit/837ae98c0d313aa20e54fc19a13f67f927e81e52) Thanks [@AbianS](https://github.com/AbianS)! - Add team management and project-level RBAC.

  **Server (`@rustrak/server`)**

  - New `teams`, `team_members`, `project_members` tables with migration
  - Team routes: create, get, update, delete, member management
  - Project member routes: add/remove members, role assignment (owner/admin/member)
  - `access` service: permission checks across all routes
  - RBAC extractors and middleware applied to projects, issues, events, source maps, alerts, tokens
  - `require_admin` middleware ordering fix on `list_channels`
  - Integration tests: `team_rbac_test.rs`

  **Client (`@rustrak/client`)**

  - New resources: `TeamResource`, `MembersResource`, `InvitationsResource`
  - New schemas and types: `team`, `member`, `invitation`
  - Updated `UserSchema` with role fields
  - Integration tests for all new resources

  **UI (`webview-ui`)**

  - Settings > Team page: invite members, list members, manage roles
  - Pending invitations list with accept/revoke
  - Project header with members dialog and role-based actions
  - `/invite/[token]` accept invitation flow
  - Hide global admins from project add-member list

  **MCP (`@rustrak/mcp`)**

  - New `team` tools: `list_team_members`, `invite_member`, `remove_member`, `update_member_role`
  - Fix alerts tools authorization (`require_admin` ordering)
  - Integration and unit tests for team tools

  **Docs**

  - New `usage/team.mdx`: team management guide
  - Updated `sdks/mcp.mdx`: team tools documentation

## 0.3.3

### Patch Changes

- [`f748f8c`](https://github.com/rustrak/rustrak/commit/f748f8cce27cb6599a2503aec74b257778b05866) Thanks [@AbianS](https://github.com/AbianS)! - feat(alerts): two-tier integrations with global credentials and per-rule routing override

  - Add alert integrations hub UI with collapsible section layout
  - Add two-tier alert routing: global channel credentials + per-rule override
  - Redesign alert rule form dialog
  - Remove legacy `channel_ids` field from alert rules
  - Add `alert-integrations` and `alert-channels` resources to client package
  - Fix source maps chunk upload to accept non-SHA1 multipart field names
  - Fix project event counts not decrementing when an issue is deleted
  - Regenerate OpenAPI spec with updated alert models

## 0.3.2

### Patch Changes

- [`27f6a8a`](https://github.com/rustrak/rustrak/commit/27f6a8a51e8526cc3db8f1116f8449225d5674c8) Thanks [@AbianS](https://github.com/AbianS)! - Fix non-SHA1 multipart field names in chunk upload and decrement project event counts when an issue is deleted.

## 0.3.1

### Patch Changes

- [`5a0854b`](https://github.com/rustrak/rustrak/commit/5a0854bfd62e1e7e7267b89de248bfab40707b4c) Thanks [@AbianS](https://github.com/AbianS)! - chore: migrate repository to rustrak GitHub organization and Docker Hub

## 0.3.0

### Minor Changes

- [`fd768de`](https://github.com/rustrak/rustrak/commit/fd768de0816ba6eeeaa26ed8893d82bd6224fd2b) Thanks [@AbianS](https://github.com/AbianS)! - Add source map upload and stack frame rewriting support.

  ## @rustrak/server

  - **Source map processing pipeline** — New `POST /api/projects/{id}/files/` endpoint accepts artifact bundles (gzip/zip) and individual `.map` files via multipart upload, stores chunks, and assembles them asynchronously (workers/sourcemap_assembly.rs)
  - **Frame rewriting** — Digest worker now resolves minified stack frames to original source positions using stored source maps; file/line/col/context_line are rewritten in-place before event storage
  - **Assembly state machine** — chunk upload → assembly job → frame rewriting with retry logic; `retry_count` resets on re-queue; HTTP 200 with `missingChunks` field returned for assembly error state (Sentry protocol compliant)
  - **Migrations** — two new migrations: remove issue soft delete (`20260521`), source maps tables (`20260522`)
  - **Hard delete for issues** — `deleted_at` soft delete replaced with immediate CASCADE hard delete; reduces storage and simplifies queries

  ## @rustrak/client

  - **`SourceMapsResource`** — New resource class implementing the Sentry artifact bundle upload protocol: `createArtifactBundle()`, `uploadChunk()`, `assembleArtifacts()` with chunk-hash-keyed multipart fields
  - Exported from package root alongside existing resources

  ## webview-ui

  - Fix breadcrumb rendering — level badge and message display corrected after PR [#89](https://github.com/rustrak/rustrak/issues/89) review
  - Fix event display — improved titles, tags layout, and breadcrumb columns in event detail view

  ## docs

  - New `/usage/source-maps` page with upload guide and environment setup
  - Blog post: "Source Maps in Rust" covering the implementation approach
  - Updated environment reference with source map related config

## 0.2.5

### Patch Changes

- [`324cefd`](https://github.com/rustrak/rustrak/commit/324cefdfbd305d1e53e79ac10c55ca52cc8ef8a4) Thanks [@AbianS](https://github.com/AbianS)! - Fix PUBLIC_URL env var for DSN generation, replace issue soft delete with hard delete, and bump astral-tokio-tar to address RUSTSEC-2026-0145.

  - `@rustrak/server`: Add `PUBLIC_URL` environment variable support so the DSN returned by the server uses the correct public-facing host instead of the internal bind address
  - `@rustrak/server`: Replace issue soft delete with hard delete — issues and their child events/groupings are now removed permanently via CASCADE on DELETE
  - `@rustrak/server`: Bump `astral-tokio-tar` to 0.6.2 to resolve security advisory RUSTSEC-2026-0145
  - `docs`: Document `PUBLIC_URL` in environment reference, quickstart, production guide, and troubleshooting pages

## 0.2.4

### Patch Changes

- [`40ba761`](https://github.com/rustrak/rustrak/commit/40ba76136d2c455fc22fcc1b99850eb3d29769bd) Thanks [@AbianS](https://github.com/AbianS)! - **server**: migrate all alert-channel and alert-rule endpoints from `AuthenticatedUser` to `ApiAuth` extractor, enabling bearer token access to the alerts API

  **client**: remove `private` flag and add `publishConfig` for npm publishing; bump zod to 4.4.3, msw to 2.14.6, vitest to 4.1.6, @types/node to 25.8.0

  **mcp**: wire npm publish in CI pipeline for initial public release of `@rustrak/mcp`

## 0.2.3

### Patch Changes

- [`7fd41b8`](https://github.com/rustrak/rustrak/commit/7fd41b8669b24e57582673c4502c52662482b085) Thanks [@AbianS](https://github.com/AbianS)! - Bug fixes for ingest, auth, Slack alerts, and UI stability

  - fix(ingest): raise payload size limit to 100MB
  - fix(digest): delete orphaned temp files on processing error
  - fix(projects): retry slug INSERT on unique collision instead of 409
  - fix(auth): propagate DB errors from ApiAuth instead of masking as 401; accept Bearer tokens on management API endpoints
  - fix(slack): guard token redaction, reject whitespace-only channel, prevent silent data loss on bot_token channel edit
  - fix(alerts): use project id instead of slug in alert issue URL
  - fix(docker): build server with postgres feature in dev compose
  - fix(ui): remove theme-dependent syntax highlighter to fix stack trace hydration mismatch

## 0.2.2

### Patch Changes

- [`3fc4abb`](https://github.com/rustrak/rustrak/commit/3fc4abba96170c7fbbac708aeb0296c7e759818c) Thanks [@AbianS](https://github.com/AbianS)! - ## webview-ui

  ### Features

  - **Skeleton loading states** — issue and event detail routes now show skeleton UI while fetching, eliminating layout shift on navigation
  - **Full mobile responsiveness** — projects page, project detail, settings section, event detail, and global header all adapted for small screens
  - **Base UI migration** — replaced all Radix UI primitives (shadcn/ui) with Base UI equivalents; corrected data attribute selectors and dropdown widths; rewired form a11y and tabs keyboard orientation
  - **Brand icon** — replaced generic Terminal icon with the Rustrak bolt SVG logo icon across the UI

  ### Bug Fixes

  - Fixed stale state on issue dropdown actions by passing `id` directly instead of through closure capture
  - Fixed sticky event sidebar not respecting viewport height
  - Fixed API docs link in tokens settings page
  - Restored correct keyboard orientation for tab components after Base UI migration

  ## @rustrak/server

  ### Maintenance

  - Updated Rust dependencies: tokio `1.52.1 → 1.52.3`, reqwest `0.13.2 → 0.13.3`, lettre `0.11.21 → 0.11.22`, sentry `0.47.0 → 0.48.2`, utoipa `5.x → 5.5.0`

  ## docs

  ### Content

  - Added initial Sentry protocol compatibility drift report documenting deviations between Rustrak's ingestion implementation and the official Sentry envelope protocol

## 0.2.1

### Patch Changes

- [#44](https://github.com/rustrak/rustrak/pull/44) [`4a84415`](https://github.com/rustrak/rustrak/commit/4a84415d867b5a1f15f11006278527671d62b242) Thanks [@AbianS](https://github.com/AbianS)! - Upgrade all dependencies to latest versions across the monorepo.

  - TypeScript 6.0.3 + Node.js engines >=22 across all packages
  - ky 2.x migration: `prefix` (was `prefixUrl`), updated hook signatures, removed 429 from retry list to avoid `Retry-After` sleep
  - lucide-react 1.x: replaced removed `Github` brand icon with inline SVG component
  - Rust: actix-web 4.13, actix-session 0.11, tokio 1.52, sqlx 0.8.6, rand 0.10 (`RngExt`), sha2 0.11 (`hex::encode`), hmac 0.13 (`KeyInit`)

## 0.2.0

### Minor Changes

- [#39](https://github.com/rustrak/rustrak/pull/39) [`447596b`](https://github.com/rustrak/rustrak/commit/447596b77655e6c8bc24257c603d1a992fb4cb03) Thanks [@kervel](https://github.com/kervel)! - SQLite is now the default database backend

  BREAKING CHANGE: The `latest` Docker image now uses SQLite instead of PostgreSQL.

  If you are using `rustrak/rustrak-server:latest` with PostgreSQL, update your image tag:

  ```yaml
  # Before
  image: rustrak/rustrak-server:latest

  # After
  image: rustrak/rustrak-server:postgres
  ```

  No data migration required — only the image tag changes.

  New: SQLite support with zero configuration. No `DATABASE_URL` needed — data is stored automatically at `/data/rustrak.db` inside the container. Mount a volume at `/data` to persist data.

  Docker Hub now publishes two variants per release:

  - `latest` / `vX.Y.Z` → SQLite (default, no external database)
  - `postgres` / `vX.Y.Z-postgres` → PostgreSQL

  New "Database Backends" documentation page with SQLite vs PostgreSQL comparison, Docker Compose examples, and backup strategies.

## 0.1.4

### Patch Changes

- [#34](https://github.com/rustrak/rustrak/pull/34) [`54efbba`](https://github.com/rustrak/rustrak/commit/54efbba72d56130d3d3b987faf9b829c6041ab3e) Thanks [@AbianS](https://github.com/AbianS)! - chore: update dependencies

## 0.1.3

### Patch Changes

- [#23](https://github.com/rustrak/rustrak/pull/23) [`169dc0c`](https://github.com/rustrak/rustrak/commit/169dc0ce73fee276b169f403daa0ed4a00404726) Thanks [@AbianS](https://github.com/AbianS)! - feat: system alert

## 0.1.2

### Patch Changes

- [`2f7a450`](https://github.com/rustrak/rustrak/commit/2f7a450263e2fc3357c5cda614e24774810fa373) Thanks [@AbianS](https://github.com/AbianS)! - chore: second version

## 0.1.1

### Patch Changes

- [`08a1262`](https://github.com/rustrak/rustrak/commit/08a12627dbdf1a044d3a66b25b1ee113583f57f8) Thanks [@AbianS](https://github.com/AbianS)! - chore: first version

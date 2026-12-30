<div align="center">
  <a href="https://rustrak.dev">
    <img src="https://raw.githubusercontent.com/rustrak/rustrak/main/.github/assets/rustrak-wordmark.svg" alt="Rustrak" height="40" />
  </a>
  <h1>@rustrak/client</h1>
  <p>Official TypeScript client for the <a href="https://rustrak.dev">Rustrak</a> self-hosted error tracking API</p>

  <p>
    <a href="https://www.npmjs.com/package/@rustrak/client">
      <img src="https://img.shields.io/npm/v/@rustrak/client?style=flat-square&color=cb3837" alt="npm version" />
    </a>
    <a href="https://www.npmjs.com/package/@rustrak/client">
      <img src="https://img.shields.io/npm/dw/@rustrak/client?style=flat-square" alt="weekly downloads" />
    </a>
    <a href="https://bundlephobia.com/package/@rustrak/client">
      <img src="https://img.shields.io/bundlephobia/minzip/@rustrak/client?style=flat-square&label=bundle" alt="bundle size" />
    </a>
    <a href="https://github.com/rustrak/rustrak/blob/main/packages/client/LICENSE">
      <img src="https://img.shields.io/npm/l/@rustrak/client?style=flat-square" alt="license" />
    </a>
    <a href="https://github.com/rustrak/rustrak/actions/workflows/ci.yml">
      <img src="https://img.shields.io/github/actions/workflow/status/rustrak/rustrak/ci.yml?style=flat-square&label=CI" alt="CI" />
    </a>
  </p>

  <p>
    <a href="https://rustrak.dev/sdks/client">Documentation</a>
    ·
    <a href="https://github.com/rustrak/rustrak">GitHub</a>
    ·
    <a href="https://github.com/rustrak/rustrak/issues">Report a Bug</a>
  </p>
</div>

---

`@rustrak/client` is the official TypeScript client for [Rustrak](https://rustrak.dev) — an ultra-lightweight, self-hosted error tracking system compatible with any Sentry SDK. It is generated from the server's OpenAPI spec, so it covers every endpoint the server documents, and wraps each one with runtime validation, retries and structured errors. No runtime dependency besides Zod; HTTP is the platform's `fetch`.

## Installation

```bash
npm install @rustrak/client
# or
pnpm add @rustrak/client
# or
yarn add @rustrak/client
```

**Requirements**: Node.js ≥ 20 (or any runtime with `fetch`), TypeScript ≥ 5

## Quick Start

```typescript
import { RustrakClient } from '@rustrak/client';

const client = new RustrakClient({
  baseUrl: 'https://your-rustrak-instance.example.com',
  token: process.env.RUSTRAK_API_TOKEN!,
});

// Every method returns a Result. Nothing throws for an expected failure.
const projects = await client.projects.list();
if (!projects.success) {
  console.error(projects.error.kind, projects.error.message);
  return;
}
console.log(projects.data.items);

// Path parameters, query and body go in one object, named as the API names them
const issues = await client.issues.list({
  path: { project_id: 1 },
  query: { sort: 'last_seen', order: 'desc', per_page: 50 },
});

// Resolve an issue
const resolved = await client.issues.update({
  path: { project_id: 1, issue_id: 'issue-id' },
  body: { status: 'resolved' },
});
```

**[Full documentation →](https://rustrak.dev/sdks/client)**

## Features

- **Complete**: one method per operation in the server's OpenAPI spec, regenerated with the server, never written by hand
- **Validated both ways**: requests and responses are checked against Zod schemas generated from the same spec; a mismatch is a typed error, not a crash
- **No exceptions**: every method returns `Result<T, RustrakError>`, so failure is in the type, and the value survives the React server/client boundary
- **Tree-shakeable**: ESM is published one module per file with `sideEffects: false`
- **Retries**: exponential backoff on an unreachable server and on 408, 500, 502, 503 and 504, for idempotent methods (`GET`, `PUT`, `DELETE`). Not on a timeout or a 429: `isRetryable` says yes to both, but when to retry is the caller's call
- **Redacted 5xx**: a server error never carries a server-supplied message, so internal detail cannot reach a UI

## Configuration

```typescript
const client = new RustrakClient({
  baseUrl: 'https://rustrak.example.com', // required
  token: 'your-bearer-token',             // optional: omit to use the session cookie
  timeout: 30000,                         // optional, ms per attempt (default: 30000)
  maxRetries: 2,                          // optional (default: 2)
  headers: {},                            // optional custom headers
});
```

Every method takes the request's own parts and nothing else: `path`, `query`,
`body`, plus `headers` and an `AbortSignal` as `signal`.

## Error Handling

Methods do not throw. Each returns a `Result`, a plain discriminated
union mirroring Zod's `safeParse`:

```typescript
type Result<T, E> =
  | { success: true;  data: T }
  | { success: false; error: E };
```

Failures are one closed union keyed on `kind`, so the compiler forces you to
handle the case you care about and lets you ignore the rest deliberately:

```typescript
import { isRetryable, type RustrakError } from '@rustrak/client';

const result = await client.projects.list();

if (!result.success) {
  switch (result.error.kind) {
    case 'unauthenticated':
      redirect('/login');
      break;
    case 'rate_limited':
      console.log(`Retry after ${result.error.retryAfter ?? '?'}s`);
      break;
    case 'not_found':
      console.log('Gone');
      break;
    default:
      if (isRetryable(result.error)) scheduleRetry();
      else console.error(result.error.message);
  }
  return;
}

console.log(result.data);
```

### The error union

| `kind` | HTTP | `status` | Retryable | Notes |
|---|---|---|---|---|
| `validation` | 400 | ✅ | ❌ | The server rejected the request |
| `unauthenticated` | 401 | ✅ | ❌ | No session, or it expired |
| `forbidden` | 403 | ✅ | ❌ | Authenticated but not allowed |
| `not_found` | 404 | ✅ | ❌ | |
| `conflict` | 409 | ✅ | ❌ | |
| `gone` | 410 | ✅ | ❌ | |
| `payload_too_large` | 413 | ✅ | ❌ | Envelope ingestion only |
| `rate_limited` | 429 | ✅ | ✅ | Optional `retryAfter` in seconds |
| `client_error` | other 4xx | ✅ | 408 only | Catch-all, so no status is unrepresentable |
| `server_error` | 5xx | ✅ | 500, 502, 503, 504 | **Message is always a fixed generic string** |
| `network` | n/a | no | ✅ | DNS, refused connection, TLS, timeout |
| `invalid_response` | n/a | no | ❌ | 2xx whose body failed its schema |
| `invalid_request` | n/a | no | ❌ | Your input failed its schema; nothing was sent |

`status` is `number`, never a literal, so a proxy-generated 502 or a future
status is a value you can log rather than a type error.

Three things the union deliberately does **not** carry, because each embeds
information that must not cross a serialization boundary:

- `server_error` never carries the server's message. `AppError::Internal` and
  `AppError::Database` interpolate arbitrary internal text (a pool error, an OS
  errno, a filesystem path); the client discards it at construction and
  substitutes `SERVER_ERROR_MESSAGE`.
- `network` carries no `cause`. The underlying error embeds the resolved host
  and port.
- `invalid_response` carries no Zod issues. They embed the offending response
  data.

### Result helpers

```typescript
import { Ok, Err, unwrap, unwrapOr, mapResult } from '@rustrak/client';

const project = await client.projects.get({ path: { id: 1 } });
mapResult(project, (p) => p.name);
unwrap(project); // throws on failure: opting back in
unwrapOr(project, null); // see the warning below
```

> **`unwrapOr` is not for rendering.** `unwrapOr(await client.projects.list(),
> [])` shows the same empty state for "this account has no projects" and "the
> server is unreachable": the exact confusion the `Result` API exists to
> prevent, one line after the failure was produced. Use it only where the
> fallback is correct regardless of *why* the call failed (a cached-count
> optimisation, a best-effort telemetry read, a script that already logged the
> error). Anywhere a human sees the outcome, branch on `result.success` and read
> `error.kind`.

Every value in a `Result` is a plain object with `Object.prototype`. That is
what lets a failure be returned from a Server Component or a Server Action and
read in a Client Component: React's Flight serializer rejects class instances,
which is why there are no error classes here.

## TypeScript

Every request and response type in the spec is exported under the name the
spec gives it:

```typescript
import type {
  IssueResponse,     // a schema
  ProjectResponse,
  IssuesListData,    // what `client.issues.list` takes
  IssuesListResponse, // what it returns on success
  Result,
  RustrakError,
} from '@rustrak/client';
```

## API Reference

Every method, grouped as it hangs off the client (`client.issues.list(...)`).

<!-- api:start -->
<!-- Generated by `pnpm generate` from openapi.json. Do not edit by hand. -->

### Access

| Method | Endpoint | Description |
|---|---|---|
| `access.catalog()` | `GET /api/access/catalog` | Lists every resource a permission can name, with its module, scope and actions. |
| `access.me()` | `GET /api/access/me` | Returns what the caller may do, on the instance and on each project. |
| `roles.create({ body })` | `POST /api/roles` | Creates a role from permissions the caller holds themselves. |
| `roles.delete({ path })` | `DELETE /api/roles/{id}` | Deletes a role nobody holds. |
| `roles.list()` | `GET /api/roles` | Lists every role with its permissions and how often it is assigned. |
| `roles.update({ path, body })` | `PUT /api/roles/{id}` | Replaces a role's name, description and permissions. |
| `users.assignments({ path })` | `GET /api/users/{id}/assignments` | Lists the roles a user holds, on the instance and on each project. |
| `users.setAssignments({ path, body })` | `PUT /api/users/{id}/assignments` | Replaces every role and personal permission a user holds. |

### Agents

| Method | Endpoint | Description |
|---|---|---|
| `agents.conversation({ path })` | `GET /api/projects/{project_id}/agents/conversations/{conversation_id}` | Returns every AI span of a conversation's turns, oldest first, with its input and output. |
| `agents.conversations({ path, query? })` | `GET /api/projects/{project_id}/agents/conversations` | Lists conversations -- traces sharing a `gen_ai.conversation.id` -- the most recently active first. |
| `agents.duration({ path, query? })` | `GET /api/projects/{project_id}/agents/duration` | Time-bucketed avg/p95 duration for `agent`/`ai_client` spans. |
| `agents.environments({ path })` | `GET /api/projects/{project_id}/agents/environments` | The options the environment filter offers, read from the data rather than hardcoded — an installation may name its environments anything. |
| `agents.modelsCalls({ path, query? })` | `GET /api/projects/{project_id}/agents/models/calls` | Top models by LLM call count (`gen_ai.operation.type:ai_client`). |
| `agents.modelsTable({ path, query? })` | `GET /api/projects/{project_id}/agents/models` | Lists the AI models a project's agents called, with requests, tokens and latency. |
| `agents.modelsTokens({ path, query? })` | `GET /api/projects/{project_id}/agents/models/tokens` | Top models by total tokens used (`gen_ai.operation.type:ai_client`). |
| `agents.runs({ path, query? })` | `GET /api/projects/{project_id}/agents/runs` | Time-bucketed count of agent-run spans (`gen_ai.operation.type:agent`). |
| `agents.summary({ path, query? })` | `GET /api/projects/{project_id}/agents/summary` | Agent runs, LLM calls, tool calls, errors, tokens and latency over the selected window — the numbers the six charts cannot state outright. |
| `agents.tools({ path, query? })` | `GET /api/projects/{project_id}/agents/tools` | Top tools by call count (`gen_ai.operation.type:tool`). |
| `agents.toolsTable({ path, query? })` | `GET /api/projects/{project_id}/agents/tools/stats` | Lists the tools a project's agents called, with calls, errors and latency. |
| `agents.traces({ path, query? })` | `GET /api/projects/{project_id}/agents/traces` | Paginated per-trace_id aggregate (duration, tokens, tool usage) across all AI spans sharing that trace, regardless of origin. |

### Alert Channels

| Method | Endpoint | Description |
|---|---|---|
| `alertChannels.create({ body })` | `POST /api/integrations` | Creates a notification integration (webhook, Slack, email…). |
| `alertChannels.delete({ path })` | `DELETE /api/integrations/{id}` | Deletes a notification integration. |
| `alertChannels.get({ path })` | `GET /api/integrations/{id}` | Gets one notification integration. |
| `alertChannels.list()` | `GET /api/integrations` | Lists the channels alerts can go through. |
| `alertChannels.previewTemplate({ body })` | `POST /api/integrations/preview-template` | Renders a Custom Webhook template against a sample payload and hands back the body that would be sent. |
| `alertChannels.test({ path, body })` | `POST /api/integrations/{id}/test` | Sends a test notification through an integration. |
| `alertChannels.update({ path, body })` | `PATCH /api/integrations/{id}` | Updates a notification integration. |

### Alert Rules

| Method | Endpoint | Description |
|---|---|---|
| `alertRules.create({ path, body })` | `POST /api/projects/{project_id}/alert-rules` | Creates an alert rule in a project. |
| `alertRules.delete({ path })` | `DELETE /api/projects/{project_id}/alert-rules/{rule_id}` | Deletes an alert rule. |
| `alertRules.get({ path })` | `GET /api/projects/{project_id}/alert-rules/{rule_id}` | Gets one alert rule. |
| `alertRules.historyByDay({ path, query? })` | `GET /api/projects/{project_id}/alert-history/daily` | Count a project's alert deliveries per day, by outcome. |
| `alertRules.list({ path })` | `GET /api/projects/{project_id}/alert-rules` | Lists a project's alert rules. |
| `alertRules.listHistory({ path, query? })` | `GET /api/projects/{project_id}/alert-history` | Lists the alerts a project sent, newest first. |
| `alertRules.update({ path, body })` | `PATCH /api/projects/{project_id}/alert-rules/{rule_id}` | Updates an alert rule. |

### Auth

| Method | Endpoint | Description |
|---|---|---|
| `auth.acceptInvitation({ body })` | `POST /auth/accept-invitation` | Accept a pending invitation: creates the user (with the invite's email + role) and logs in. |
| `auth.changePassword({ body })` | `POST /auth/me/password` | Change the current user's password. |
| `auth.completeTwoFactorLogin({ body })` | `POST /auth/login/two-factor` | Complete a password or SSO login with a code from the authenticator app or a recovery code. |
| `auth.confirmSsoLink({ body })` | `POST /auth/sso/link` | Link the pending SSO identity to its account once the account's password is given, and sign in. |
| `auth.disableTwoFactor({ body })` | `POST /auth/me/two-factor/disable` | Turn the current user's two-factor sign-in off. |
| `auth.enableTwoFactor({ body })` | `POST /auth/me/two-factor/enable` | Turn two-factor sign-in on with a code from the secret of the setup. |
| `auth.getCurrentUser()` | `GET /auth/me` | Get current authenticated user |
| `auth.getInvitation({ path })` | `GET /auth/invitation/{token}` | Returns the invitation's details if it is still acceptable (for the accept page). |
| `auth.getTwoFactor()` | `GET /auth/me/two-factor` | Whether the current user has two-factor sign-in on. |
| `auth.login({ body })` | `POST /auth/login` | Authenticate user and create session. |
| `auth.logout()` | `POST /auth/logout` | Clear session |
| `auth.regenerateRecoveryCodes({ body })` | `POST /auth/me/two-factor/recovery-codes` | Replace the current user's recovery codes. |
| `auth.setupTwoFactor({ body })` | `POST /auth/me/two-factor/setup` | Start turning two-factor sign-in on: a new secret for the authenticator app, kept in this session until `POST /auth/me/two-factor/enable` confirms a code from it. |
| `auth.ssoCallback({ query? })` | `GET /auth/sso/callback` | Validate the provider response, resolve or provision the local account, and establish the normal Rustrak session. |
| `auth.ssoConfig()` | `GET /auth/sso/config` | Public, non-sensitive information used to render the login page. |
| `auth.ssoLink()` | `GET /auth/sso/link` | The account an SSO login matched, shown while its owner confirms. |
| `auth.ssoStart()` | `POST /auth/sso/start` | Create a one-time OIDC authorization request and retain its protections in the session. |
| `auth.updateCurrentUser({ body })` | `PATCH /auth/me` | Update the current user's presentation preferences |

### Events

| Method | Endpoint | Description |
|---|---|---|
| `events.downloadAttachment({ path })` | `GET /api/projects/{project_id}/attachments/{attachment_id}` | Downloads an attachment. |
| `events.get({ path })` | `GET /api/projects/{project_id}/issues/{issue_id}/events/{event_id}` | Gets a single event with full data |
| `events.getBySentryId({ path })` | `GET /api/projects/{project_id}/events/sentry/{event_id}` | Resolve the ID returned by a Sentry SDK without already knowing the issue. |
| `events.list({ path, query? })` | `GET /api/projects/{project_id}/issues/{issue_id}/events` | Lists events for an issue with cursor-based pagination |
| `events.listAttachments({ path })` | `GET /api/projects/{project_id}/issues/{issue_id}/events/{event_id}/attachments` | Lists the files sent with an event, such as a feedback's screenshot. |

### GitHub

| Method | Endpoint | Description |
|---|---|---|
| `github.callback({ query })` | `GET /api/github/callback` | GitHub sends the browser here after creating the app; the code trades for its credentials. |
| `github.createIssue({ path, body })` | `POST /api/projects/{project_id}/issues/{issue_id}/github/issues` | Opens a GitHub issue and links it. |
| `github.deleteProjectRepository({ path })` | `DELETE /api/projects/{project_id}/github` | Unlinks a project from its GitHub repository. |
| `github.disconnect()` | `DELETE /api/github` | Disconnects the GitHub App from this instance. |
| `github.getMyLogin()` | `GET /api/github/me` | The GitHub username assignees sync through. |
| `github.getProjectRepository({ path })` | `GET /api/projects/{project_id}/github` | Gets the GitHub repository a project is linked to. |
| `github.installed({ query })` | `GET /api/github/installed` | GitHub sends the browser here after the app is installed on an account. |
| `github.issue({ path })` | `GET /api/projects/{project_id}/issues/{issue_id}/github` | The issue's links, the commits that may have caused it, and who owns its culprit file. |
| `github.issueDraft({ path })` | `GET /api/projects/{project_id}/issues/{issue_id}/github/draft` | What creating a GitHub issue sends by default, with the templates applied, for the person to edit first. |
| `github.linkIssue({ path, body })` | `POST /api/projects/{project_id}/issues/{issue_id}/github/links` | Links an existing GitHub issue or pull request. |
| `github.manifest({ body })` | `POST /api/github/manifest` | What the dashboard posts to GitHub so GitHub creates an app already configured for this server. |
| `github.putIssueTemplate({ body })` | `PUT /api/github/issue-template` | The labels, title prefix and body footer every GitHub issue starts with, before a project's own. |
| `github.putMyLogin({ body })` | `PUT /api/github/me` | Sets or clears the caller's GitHub username, which assignees sync through. |
| `github.putProjectRepository({ path, body })` | `PUT /api/projects/{project_id}/github` | Links a project to a GitHub repository. |
| `github.repositories({ query })` | `GET /api/github/repositories` | The repositories a project can point at, for whoever may change that project's settings. |
| `github.status()` | `GET /api/github` | Shows whether a GitHub App is connected, and how. |
| `github.syncCodeowners({ path })` | `POST /api/projects/{project_id}/github/codeowners` | Copies the repository's CODEOWNERS so ownership can be answered without asking GitHub each time. |
| `github.unlinkIssue({ path })` | `DELETE /api/projects/{project_id}/issues/{issue_id}/github/links/{link_id}` |  |
| `github.webhook({ body })` | `POST /api/github/webhook` | Public, and trusted only through the signature GitHub computes with the app's webhook secret. |

### GitLab

| Method | Endpoint | Description |
|---|---|---|
| `gitlab.connect({ body })` | `PUT /api/gitlab` | Verify and connect a dedicated GitLab account. |
| `gitlab.createIssue({ path, body })` | `POST /api/projects/{project_id}/issues/{issue_id}/gitlab/issues` | Open and link a new GitLab issue. |
| `gitlab.deleteProjectRepository({ path })` | `DELETE /api/projects/{project_id}/gitlab` | Stop syncing the GitLab repository. |
| `gitlab.disconnect()` | `DELETE /api/gitlab` | Disconnect GitLab and retain historical issue links. |
| `gitlab.getMyLogin()` | `GET /api/gitlab/me` | Read your GitLab username. |
| `gitlab.getProjectRepository({ path })` | `GET /api/projects/{project_id}/gitlab` | Get the GitLab repository for this project. |
| `gitlab.issue({ path })` | `GET /api/projects/{project_id}/issues/{issue_id}/gitlab` | Show linked issues, suspect commits and GitLab code owners. |
| `gitlab.issueDraft({ path })` | `GET /api/projects/{project_id}/issues/{issue_id}/gitlab/draft` | Prepare a GitLab issue from the latest event. |
| `gitlab.linkIssue({ path, body })` | `POST /api/projects/{project_id}/issues/{issue_id}/gitlab/links` | Link an existing GitLab issue by IID or URL. |
| `gitlab.putIssueTemplate({ body })` | `PUT /api/gitlab/issue-template` | Save instance defaults for GitLab issues. |
| `gitlab.putMyLogin({ body })` | `PUT /api/gitlab/me` | Map or clear your GitLab username. |
| `gitlab.putProjectRepository({ path, body })` | `PUT /api/projects/{project_id}/gitlab` | Select a GitLab project and save its settings. |
| `gitlab.repositories({ query })` | `GET /api/gitlab/repositories` | List the allowed GitLab repositories. |
| `gitlab.status()` | `GET /api/gitlab` | Show the GitLab connection and webhook address. |
| `gitlab.syncCodeowners({ path })` | `POST /api/projects/{project_id}/gitlab/codeowners` | Refresh GitLab CODEOWNERS. |
| `gitlab.testConnection()` | `POST /api/gitlab/test` | Verify access to all configured GitLab projects. |
| `gitlab.unlinkIssue({ path })` | `DELETE /api/projects/{project_id}/issues/{issue_id}/gitlab/links/{link_id}` | Remove the link without deleting the GitLab issue. |
| `gitlab.update({ body })` | `PATCH /api/gitlab` | Update authorized projects or rotate GitLab credentials. |
| `gitlab.webhook({ body })` | `POST /api/gitlab/webhook` | Process a signed GitLab Project Hook. |

### Gitea

| Method | Endpoint | Description |
|---|---|---|
| `gitea.connect({ body })` | `PUT /api/gitea` | Connect a Gitea or Forgejo account, or replace its token. |
| `gitea.createIssue({ path, body })` | `POST /api/projects/{project_id}/issues/{issue_id}/gitea/issues` | Open and link a new Gitea issue. |
| `gitea.deleteProjectRepository({ path })` | `DELETE /api/projects/{project_id}/gitea` | Stop syncing the Gitea repository. |
| `gitea.disconnect()` | `DELETE /api/gitea` | Disconnect Gitea and retain historical issue links. |
| `gitea.getMyLogin()` | `GET /api/gitea/me` | Read your Gitea username. |
| `gitea.getProjectRepository({ path })` | `GET /api/projects/{project_id}/gitea` | Get the Gitea repository for this project. |
| `gitea.issue({ path })` | `GET /api/projects/{project_id}/issues/{issue_id}/gitea` | Show linked issues, suspect commits and Gitea code owners. |
| `gitea.issueDraft({ path })` | `GET /api/projects/{project_id}/issues/{issue_id}/gitea/draft` | Prepare a Gitea issue from the latest event. |
| `gitea.linkIssue({ path, body })` | `POST /api/projects/{project_id}/issues/{issue_id}/gitea/links` | Link an existing Gitea issue by number or URL. |
| `gitea.newWebhookSecret()` | `POST /api/gitea/webhook-secret` | Make a new webhook secret, which replaces the one Gitea has. |
| `gitea.putIssueTemplate({ body })` | `PUT /api/gitea/issue-template` | Save instance defaults for Gitea issues. |
| `gitea.putMyLogin({ body })` | `PUT /api/gitea/me` | Map or clear your Gitea username. |
| `gitea.putProjectRepository({ path, body })` | `PUT /api/projects/{project_id}/gitea` | Select a Gitea repository and save its settings. |
| `gitea.repositories({ query })` | `GET /api/gitea/repositories` | List the repositories the Gitea account can write to. |
| `gitea.status()` | `GET /api/gitea` | Show the Gitea connection and webhook address. |
| `gitea.syncCodeowners({ path })` | `POST /api/projects/{project_id}/gitea/codeowners` | Refresh Gitea CODEOWNERS. |
| `gitea.testConnection()` | `POST /api/gitea/test` | Check the Gitea account can write to every connected repository. |
| `gitea.unlinkIssue({ path })` | `DELETE /api/projects/{project_id}/issues/{issue_id}/gitea/links/{link_id}` | Remove the link without deleting the Gitea issue. |
| `gitea.webhook({ body })` | `POST /api/gitea/webhook` | Process a signed Gitea webhook. |

### Health

| Method | Endpoint | Description |
|---|---|---|
| `health.liveness()` | `GET /health` | Liveness check - is the process running? |
| `health.readiness()` | `GET /health/ready` | Readiness check - is the service ready to handle requests? |
| `health.version()` | `GET /health/version` | Version check - returns the server version compiled from Cargo.toml. |

### Invitations

| Method | Endpoint | Description |
|---|---|---|
| `invitations.create({ body })` | `POST /api/invitations` | Create an invitation (needs `invitations:create`) |
| `invitations.emailStatus()` | `GET /api/invitations/email-status` | Whether invitation emails can be sent (needs `invitations:read`) |
| `invitations.list()` | `GET /api/invitations` | List invitations (needs `invitations:read`) |
| `invitations.resend({ path })` | `POST /api/invitations/{id}/resend` | Email the invite link again (needs `invitations:create`) |
| `invitations.revoke({ path })` | `DELETE /api/invitations/{id}` | Revoke a pending invitation (needs `invitations:delete`) |

### Issues

| Method | Endpoint | Description |
|---|---|---|
| `environments.list({ path })` | `GET /api/projects/{project_id}/environments` | Lists the environments a project's issues have been seen in, by name. |
| `feedback.list({ path, query? })` | `GET /api/projects/{project_id}/feedback` | Lists user feedback with what each user submitted. |
| `feedback.listAll({ query? })` | `GET /api/feedback` | Lists user feedback across every project the reader can read issues on. |
| `issues.bulkDelete({ path, body })` | `DELETE /api/projects/{project_id}/issues` | Deletes many issues at once, selected by id or by filter. |
| `issues.bulkUpdate({ path, body })` | `PUT /api/projects/{project_id}/issues` | Sets the status or priority of many issues at once, by id. |
| `issues.createComment({ path, body })` | `POST /api/projects/{project_id}/issues/{issue_id}/comments` | Add a note. |
| `issues.createUserReport({ path, body })` | `POST /api/projects/{project_id}/issues/{issue_id}/user-reports` | Attach user feedback to an issue. |
| `issues.delete({ path })` | `DELETE /api/projects/{project_id}/issues/{issue_id}` | Hard-deletes an issue and all associated events |
| `issues.get({ path })` | `GET /api/projects/{project_id}/issues/{issue_id}` | Gets a single issue by ID |
| `issues.getActivity({ path })` | `GET /api/projects/{project_id}/issues/{issue_id}/activity` | Chronological activity log (incl. comments). |
| `issues.getAggregates({ path })` | `GET /api/projects/{project_id}/issues/{issue_id}/aggregates` | Returns the unique user count and top tags for the issue. |
| `issues.getHashes({ path })` | `GET /api/projects/{project_id}/issues/{issue_id}/hashes` | Lists the grouping hashes that map to an issue. |
| `issues.getStats({ path, query? })` | `GET /api/projects/{project_id}/issues/{issue_id}/stats` | Zero-filled event-count timeseries. |
| `issues.getTagValues({ path })` | `GET /api/projects/{project_id}/issues/{issue_id}/tags/{key}` | Lists the distinct values (with counts) for a tag key across the issue. |
| `issues.list({ path, query? })` | `GET /api/projects/{project_id}/issues` | Lists issues for a project with offset-based pagination |
| `issues.listAll({ query? })` | `GET /api/issues` | Lists issues across every project the reader can read issues on, in the same shape and pages as a project's list. |
| `issues.listUserReports({ path, query? })` | `GET /api/projects/{project_id}/issues/{issue_id}/user-reports` | List user feedback for an issue. |
| `issues.markSeen({ path })` | `POST /api/projects/{project_id}/issues/{issue_id}/seen` | Mark the issue as seen by the current user. |
| `issues.setBookmark({ path, body })` | `PUT /api/projects/{project_id}/issues/{issue_id}/bookmark` | Set/clear the per-user bookmark. |
| `issues.setSubscription({ path, body })` | `PUT /api/projects/{project_id}/issues/{issue_id}/subscription` | Set/clear the per-user subscription. |
| `issues.update({ path, body })` | `PATCH /api/projects/{project_id}/issues/{issue_id}` | Updates issue state (resolve, mute, etc.) |

### Logs

| Method | Endpoint | Description |
|---|---|---|
| `logs.attributeValues({ path })` | `GET /api/projects/{project_id}/logs/attributes/{key}/values` | Lists the values a string attribute takes in a project's recent logs, the most common first. |
| `logs.attributes({ path })` | `GET /api/projects/{project_id}/logs/attributes` | Lists the attributes a project's recent logs carry, each with its type, for the search to offer as filters. |
| `logs.get({ path })` | `GET /api/projects/{project_id}/logs/{log_id}` | Returns one of a project's logs, wherever it falls in the list. |
| `logs.list({ path, query? })` | `GET /api/projects/{project_id}/logs` | Lists logs for a project with offset-based pagination (newest first by log timestamp), optionally filtered by level, trace id, message and window. |
| `logs.volume({ path, query? })` | `GET /api/projects/{project_id}/logs/volume` | Counts a project's logs per level over time, with the list's filters. |

### Members

| Method | Endpoint | Description |
|---|---|---|
| `members.candidates({ path })` | `GET /api/projects/{project_id}/members/candidates` | Lists the people and the roles the caller can give on the project, so it takes neither `users:read` nor `roles:read` to manage its members. |
| `members.list({ path })` | `GET /api/projects/{project_id}/members` | Lists everyone holding a role on the project, with those roles; personal permissions are not roles. |
| `members.remove({ path })` | `DELETE /api/projects/{project_id}/members/{user_id}` | Removes the roles a user holds on this project; roles on all projects and personal permissions stay. |
| `members.upsert({ path, body })` | `PUT /api/projects/{project_id}/members` | Sets the roles a user holds on the project. |

### Metric monitors

| Method | Endpoint | Description |
|---|---|---|
| `metricMonitors.create({ path, body })` | `POST /api/projects/{project_id}/metric-monitors` | Creates a metric monitor: a threshold on a metric query, read over its window, every minute for a short one and up to every 15 for a day. |
| `metricMonitors.delete({ path })` | `DELETE /api/projects/{project_id}/metric-monitors/{monitor_id}` | Deletes a metric monitor. |
| `metricMonitors.get({ path })` | `GET /api/projects/{project_id}/metric-monitors/{monitor_id}` | Returns one metric monitor. |
| `metricMonitors.list({ path })` | `GET /api/projects/{project_id}/metric-monitors` | Lists a project's metric monitors, each with where it stood at its last evaluation. |
| `metricMonitors.update({ path, body })` | `PUT /api/projects/{project_id}/metric-monitors/{monitor_id}` | Replaces a metric monitor's query and rule. |

### Metrics

| Method | Endpoint | Description |
|---|---|---|
| `metrics.aggregates({ path, query })` | `GET /api/projects/{project_id}/metrics/aggregates` | Aggregates one metric over the whole window, optionally one row per value of an attribute. |
| `metrics.attributes({ path, query })` | `GET /api/projects/{project_id}/metrics/attributes` | Lists the attribute keys one metric's latest samples carry, the ones it can be grouped or filtered by. |
| `metrics.list({ path, query? })` | `GET /api/projects/{project_id}/metrics` | Lists the application metrics a project sent in the window, each with its type, unit, sample count and latest sample. |
| `metrics.overview({ path, query? })` | `GET /api/projects/{project_id}/metrics/overview` | Summarizes a project's metrics over the window: how many metrics and samples against the window before, samples per bucket by type, and each metric's samples per bucket. |
| `metrics.samples({ path, query })` | `GET /api/projects/{project_id}/metrics/samples` | Lists one metric's samples, newest first unless sorted otherwise, each with the trace it was recorded in. |
| `metrics.timeseries({ path, query })` | `GET /api/projects/{project_id}/metrics/timeseries` | Aggregates one metric over time, optionally split by an attribute. |

### Monitors

| Method | Endpoint | Description |
|---|---|---|
| `monitors.create({ path, body })` | `POST /api/projects/{project_id}/monitors` | Creates a cron monitor in a project. |
| `monitors.delete({ path })` | `DELETE /api/projects/{project_id}/monitors/{slug}` | Deletes a cron monitor and its check-ins. |
| `monitors.get({ path })` | `GET /api/projects/{project_id}/monitors/{slug}` | Gets one cron monitor. |
| `monitors.list({ path })` | `GET /api/projects/{project_id}/monitors` | Lists a project's cron monitors. |
| `monitors.listCheckins({ path, query? })` | `GET /api/projects/{project_id}/monitors/{slug}/checkins` | Lists a cron monitor's check-ins, newest first. |
| `monitors.stats({ path, query? })` | `GET /api/projects/{project_id}/monitor-stats` | Counts the check-ins of a project's monitors by status over a window, bucket by bucket. |
| `monitors.update({ path, body })` | `PUT /api/projects/{project_id}/monitors/{slug}` | Updates a cron monitor. |

### OAuth

| Method | Endpoint | Description |
|---|---|---|
| `oauth.decideAuthorization({ body })` | `POST /api/oauth/authorize` | Approves or denies an authorization request as the signed-in user. |
| `oauth.getAuthorization({ query })` | `GET /api/oauth/authorize` | Verifies an authorization request and says who is asking. |
| `oauth.listGrants()` | `GET /api/oauth/grants` | Lists the assistants connected to the signed-in user's account. |
| `oauth.revokeGrant({ path })` | `DELETE /api/oauth/grants/{id}` | Disconnects an assistant: its tokens stop working at once. |

### Projects

| Method | Endpoint | Description |
|---|---|---|
| `projects.create({ body })` | `POST /api/projects` | Create a new project |
| `projects.delete({ path })` | `DELETE /api/projects/{id}` | Delete a project. |
| `projects.get({ path })` | `GET /api/projects/{id}` | Get a project by ID |
| `projects.getRateLimits()` | `GET /api/rate-limits` | What a project without limits of its own follows |
| `projects.list({ query? })` | `GET /api/projects` | List projects with pagination. |
| `projects.listSelectorSuggestions({ path, query? })` | `GET /api/projects/{id}/data-scrubbing-selector-suggestions` | List the selectors a data scrubbing rule can use to name an event's fields, with what they held. |
| `projects.update({ path, body })` | `PATCH /api/projects/{id}` | Update a project |

### Releases

| Method | Endpoint | Description |
|---|---|---|
| `releases.create({ path, body })` | `POST /api/0/projects/{org_slug}/{project_slug}/releases/` | Sentry-compatible release creation. |
| `releases.createDeploy({ path, body })` | `POST /api/0/organizations/{org_slug}/releases/{version}/deploys/` | Records that a release went out to an environment, in each of its projects or the listed ones: `sentry-cli releases deploys new`. |
| `releases.createInOrganization({ path, body })` | `POST /api/0/organizations/{org_slug}/releases/` | Creates a release in each listed project, as `sentry-cli releases new` does. |
| `releases.deleteInOrganization({ path })` | `DELETE /api/0/organizations/{org_slug}/releases/{version}/` | Deletes a release from every project that has it, unless an issue started in it or it has health data, as Sentry refuses to. |
| `releases.finalize({ path, body })` | `PUT /api/0/projects/{org_slug}/{project_slug}/releases/{version}/` | Generic partial update (`ref`, `url`, `dateReleased`). |
| `releases.get({ path, query? })` | `GET /api/projects/{project_id}/releases/{release}` | Gets one release with its events, new issues, environments and session health. |
| `releases.getInOrganization({ path })` | `GET /api/0/organizations/{org_slug}/releases/{version}/` | Across the projects the caller can read, as `sentry-cli releases info` reads it. |
| `releases.list({ path, query? })` | `GET /api/projects/{project_id}/releases` | Lists a project's releases, newest first, with the events, new issues, environments and session health of each. |
| `releases.listCommits({ path })` | `GET /api/0/organizations/{org_slug}/releases/{version}/commits/` | Commits in the order they were set: `sentry-cli releases info --show-commits`. |
| `releases.listDeploys({ path })` | `GET /api/0/organizations/{org_slug}/releases/{version}/deploys/` | Deploys, the latest per project and environment: `sentry-cli releases deploys list`. |
| `releases.listInOrganization({ path })` | `GET /api/0/organizations/{org_slug}/releases/` | The releases of every project the caller can read, newest first: `sentry-cli releases list` without a project. |
| `releases.listInProject({ path })` | `GET /api/0/projects/{org_slug}/{project_slug}/releases/` | One project's releases, newest first: `sentry-cli releases list` with a project. |
| `releases.newIssues({ path, query? })` | `GET /api/projects/{project_id}/releases/{release}/new-issues` | Lists the issues first seen in a release. |
| `releases.previousWithCommits({ path })` | `GET /api/0/organizations/{org_slug}/releases/{version}/previous-with-commits/` | The release before this one that has commits, or `{}`: where `sentry-cli releases set-commits` starts reading git. |
| `releases.updateInOrganization({ path, body })` | `PUT /api/0/organizations/{org_slug}/releases/{version}/` | Updates a release in every project that has it: `ref`, `url` and `dateReleased`, which is what `sentry-cli releases finalize` sends. |

### Replays

| Method | Endpoint | Description |
|---|---|---|
| `replays.delete({ path })` | `DELETE /api/projects/{project_id}/replays/{replay_id}` | Deletes a session replay and its recording. |
| `replays.errors({ path })` | `GET /api/projects/{project_id}/replays/{replay_id}/errors` | Lists the errors sent while a replay was recording, each with its issue. |
| `replays.facets({ path })` | `GET /api/projects/{project_id}/replays/facets` | Returns the browsers, systems, environments and releases a project's replays were recorded on, for the list's filters. |
| `replays.get({ path })` | `GET /api/projects/{project_id}/replays/{replay_id}` | Returns one session replay. |
| `replays.list({ path, query? })` | `GET /api/projects/{project_id}/replays` | Lists a project's session replays, the latest started first unless sorted. |
| `replays.recording({ path })` | `GET /api/projects/{project_id}/replays/{replay_id}/recording` | Returns a replay's recording: one array of rrweb events per segment, as Sentry's `recording-segments` does. |
| `replays.selectors({ path, query? })` | `GET /api/projects/{project_id}/replays/selectors` | Ranks the elements of a project's pages that clicks went unanswered on: its dead and rage clicks, by element, the most dead first. |
| `replays.tags({ path })` | `GET /api/projects/{project_id}/replays/{replay_id}/tags` | Lists a replay's tags, each key with every value it took across the replay's segments, sorted by key. |
| `replays.traces({ path })` | `GET /api/projects/{project_id}/replays/{replay_id}/traces` | Lists the transactions of the traces a replay recorded, oldest first. |
| `replays.video({ path })` | `GET /api/projects/{project_id}/replays/{replay_id}/videos/{segment_id}` | Returns the video of a mobile replay's segment. |

### Saved Views

| Method | Endpoint | Description |
|---|---|---|
| `savedViews.create({ path, body })` | `POST /api/projects/{project_id}/views` | Saves a project page's address as a view, personal unless `visibility` is `project`. |
| `savedViews.delete({ path })` | `DELETE /api/projects/{project_id}/views/{view_id}` | Deletes a project view. |
| `savedViews.list({ path, query })` | `GET /api/projects/{project_id}/views` | Lists the views of one project page the caller sees: their own and the shared ones. |
| `savedViews.setDefault({ path, body })` | `PUT /api/projects/{project_id}/views/default` | Sets or clears the view a project page opens on, for the caller or the project. |
| `savedViews.update({ path, body })` | `PATCH /api/projects/{project_id}/views/{view_id}` | Renames a project view, or changes its address or who sees it. |
| `workspaceViews.create({ body })` | `POST /api/views` | Saves a workspace page's address as a view, personal unless `visibility` is `project`. |
| `workspaceViews.delete({ path })` | `DELETE /api/views/{view_id}` | Deletes a workspace view. |
| `workspaceViews.list({ query })` | `GET /api/views` | Lists the views of one workspace page (one that spans every project). |
| `workspaceViews.setDefault({ body })` | `PUT /api/views/default` | Sets or clears the view a workspace page opens on, for the caller or everyone. |
| `workspaceViews.update({ path, body })` | `PATCH /api/views/{view_id}` | Renames a workspace view, or changes its address or who sees it. |

### Schedules

| Method | Endpoint | Description |
|---|---|---|
| `schedules.preview({ body })` | `POST /api/schedules/preview` | Validates a schedule and lists its next five runs from now, so no client ever parses a crontab itself. |

### Sentry API

| Method | Endpoint | Description |
|---|---|---|
| `sentry.getIssue({ path })` | `GET /api/0/issues/{issue_id}/` | One issue with its releases and its 24h and 30d series (Sentry's `GroupDetailsEndpoint`). |
| `sentry.getLatestEvent({ path })` | `GET /api/0/issues/{issue_id}/events/latest/` | The issue's most recent event (Sentry's `GroupEventDetailsEndpoint`, `issues/endpoints/group_event_details.py`). |
| `sentry.listIssues({ path, query? })` | `GET /api/0/projects/{org_slug}/{project_slug}/issues/` | Issues, filtered by `query`, sorted by `sort` and paginated by `cursor` (Sentry's `ProjectGroupIndexEndpoint`, `issues/endpoints/project_group_index.py`). |
| `sentry.listOrganizationIssues({ path, query? })` | `GET /api/0/organizations/{org_slug}/issues/` | Issues across projects, narrowed by `project`, filtered by `query`, sorted by `sort` and paginated by `cursor` (Sentry's `OrganizationGroupIndexEndpoint`, `issues/endpoints/organization_group_index.py`). |
| `sentry.listOrganizations()` | `GET /api/0/organizations/` | The organizations the token belongs to (Sentry's `OrganizationIndexEndpoint`): always the one synthetic org. |
| `sentry.listProjects({ query? })` | `GET /api/0/projects/` | The projects the token can see, newest first (Sentry's `ProjectIndexEndpoint`, `core/endpoints/project_index.py`). |
| `sentry.listRepos({ path })` | `GET /api/0/organizations/{org_slug}/repos/` | The code repositories connected to the organization (Sentry's `OrganizationRepositoriesEndpoint`). |
| `sentry.openIssue({ path })` | `GET /{org_slug}/{project_slug}/issues/{issue_id}` | The issue page GitLab's "View in Sentry" opens: Sentry redirects this legacy path to the issue (`static/app/router/routes.tsx`), Rustrak to its dashboard. |
| `sentry.submitUserFeedback({ path, body })` | `POST /api/0/projects/{org_slug}/{project_slug}/user-feedback/` | Submit a user report about an error event (Sentry's `ProjectUserReportsEndpoint`, `feedback/endpoints/project_user_reports.py`). |
| `sentry.updateIssue({ path, body })` | `PUT /api/0/issues/{issue_id}/` | Sets an issue's status and returns the issue (Sentry's `GroupDetailsEndpoint.put`). |

### Sessions

| Method | Endpoint | Description |
|---|---|---|
| `sessions.getStats({ path, query? })` | `GET /api/projects/{project_id}/sessions/stats` | Session counts by release, for release health. |
| `sessions.getSummary({ path, query? })` | `GET /api/projects/{project_id}/sessions/summary` | Totals and crash-free rates for a project's sessions. |
| `sessions.getTimeseries({ path, query? })` | `GET /api/projects/{project_id}/sessions/timeseries` | Session counts over time, bucketed for a chart. |

### Settings

| Method | Endpoint | Description |
|---|---|---|
| `settings.getMcp()` | `GET /api/settings/mcp` | Whether the MCP endpoint at `/mcp` is on. |
| `settings.updateMcp({ body })` | `PUT /api/settings/mcp` | Turns the MCP endpoint at `/mcp` on or off (needs `mcp:update`). |

### Sidebar

| Method | Endpoint | Description |
|---|---|---|
| `sidebar.getProjects()` | `GET /api/sidebar/projects` | How your sidebar lists the projects. |
| `sidebar.updateProjects({ body })` | `PUT /api/sidebar/projects` | Replace how your sidebar lists the projects. |

### Source Maps

| Method | Endpoint | Description |
|---|---|---|
| `debugFiles.assemble({ path, body })` | `POST /api/0/projects/{org_slug}/{project_slug}/files/difs/assemble/` | Assemble uploaded chunks into debug information files (ProGuard mappings, JVM source bundles). |
| `debugFiles.upload({ path, body })` | `POST /api/0/projects/{org_slug}/{project_slug}/files/dsyms/` | Upload a zip of debug information files (the path `sentry-cli upload-proguard` takes). |
| `sourceMaps.artifactBundleAssemble({ path, body })` | `POST /api/0/organizations/{org_slug}/artifactbundle/assemble/` | Assembles uploaded chunks into an artifact bundle (sentry-cli `sourcemaps upload`). |
| `sourceMaps.chunkUpload({ path, body })` | `POST /api/0/organizations/{org_slug}/chunk-upload/` | Receives chunks of a source map or debug file upload from sentry-cli. |
| `sourceMaps.chunkUploadCapability({ path })` | `GET /api/0/organizations/{org_slug}/chunk-upload/` | Describes how sentry-cli should upload chunks: size, concurrency and accepted kinds. |
| `sourceMaps.list({ path })` | `GET /api/0/projects/{org_slug}/{project_slug}/files/source-maps/` | Lists a project's uploaded source map artifacts (sentry-cli). |
| `sourceMaps.orgDetails({ path })` | `GET /api/0/organizations/{org_slug}/` | Always returns 200 with synthetic org data — sentry-cli validates this before uploading. |

### Spans

| Method | Endpoint | Description |
|---|---|---|
| `spans.get({ path })` | `GET /api/projects/{project_id}/spans/{span_id}` | Returns one span together with its attributes and tags — the `gen_ai.*` payload (prompts, responses, tool arguments and results) that the list response deliberately omits, since `spans.data` is untrimmed and a whole trace's worth of it would dwarf the waterfall it is drawn from. |
| `spans.list({ path, query? })` | `GET /api/projects/{project_id}/spans` | Lists spans for a project with offset-based pagination (newest by start_timestamp first), optionally filtered by op/status/trace_id, over a window of 90 days at most (every span of a trace when only `trace_id` is given). |

### Stats

| Method | Endpoint | Description |
|---|---|---|
| `stats.getEventTimeseries({ path, query? })` | `GET /api/projects/{project_id}/events/stats` | Counts a project's events over time, bucketed for a chart. |
| `stats.getSummary({ path, query? })` | `GET /api/projects/{project_id}/stats/summary` | Headline figures for a project's overview: events, new and open issues. |

### Storage

| Method | Endpoint | Description |
|---|---|---|
| `storage.compact()` | `POST /api/storage/compaction` | Gives the space deleted data held back to the disk: on SQLite it rewrites a file created before incremental mode, on Postgres it rewrites each table retention deletes from (`VACUUM FULL`), locking that table while it does. |
| `storage.executeCleanup({ body })` | `POST /api/storage/cleanup` | Starts deleting old data and the issues it empties. |
| `storage.gcSourceMaps()` | `POST /api/storage/source-maps/gc` | Delete orphaned source maps (DB + disk). |
| `storage.getAge()` | `GET /api/storage/age` | Rows per age bucket, per project and kind. |
| `storage.getCleanupStatus()` | `GET /api/storage/cleanup/status` | Progress of the running cleanup, or the outcome of the last one. |
| `storage.getCompaction()` | `GET /api/storage/compaction` | Whether the database file shrinks when data is deleted, and the disk a one-off compaction needs. |
| `storage.getPlugins()` | `GET /api/storage/plugins` | Lists each installed plugin's data: its file, its quota, and its history (the tables with `created_at`) against its retention. |
| `storage.getProjects()` | `GET /api/storage/projects` | Per-project counts and estimated weight. |
| `storage.getRetention()` | `GET /api/storage/retention` | Gets the retention settings and the cleanup schedule. |
| `storage.getSummary()` | `GET /api/storage/summary` | Row counts, DB size, and source-map weight. |
| `storage.previewCleanup({ body })` | `POST /api/storage/cleanup/preview` | Dry-run count, mutates nothing. |
| `storage.previewRetention({ body })` | `POST /api/storage/retention/preview` | What saving these settings would delete on the next cleanup, without saving or deleting anything. |
| `storage.previewSourceMapGc()` | `POST /api/storage/source-maps/gc/preview` | Dry-run orphan count, deletes nothing. |
| `storage.runRetention()` | `POST /api/storage/retention/run` | Enforces the saved retention now, without waiting for the schedule. |
| `storage.updateRetention({ body })` | `PUT /api/storage/retention` | Updates the retention settings; the next cleanup is scheduled at once. |

### Team

| Method | Endpoint | Description |
|---|---|---|
| `team.createUser({ body })` | `POST /api/team` | Create an account ahead of its first SSO sign-in (needs `users:create`). |
| `team.deleteUser({ path })` | `DELETE /api/team/{user_id}` | Remove a user from the instance (needs `users:delete`) |
| `team.list()` | `GET /api/team` | List all users (needs `users:read`) |
| `team.resetTwoFactor({ path })` | `DELETE /api/team/{user_id}/two-factor` | Turn off a user's two-factor sign-in, for someone who lost their authenticator and recovery codes (needs `users:update`). |
| `team.updateRole({ path, body })` | `PATCH /api/team/{user_id}/role` | Change a user's global role (needs `users:update`) |

### Telemetry

| Method | Endpoint | Description |
|---|---|---|
| `telemetry.preview()` | `GET /api/telemetry/preview` | Shows the exact anonymous telemetry report this instance would send. |

### Tokens

| Method | Endpoint | Description |
|---|---|---|
| `tokens.create({ body })` | `POST /api/tokens` | Create a new token |
| `tokens.delete({ path })` | `DELETE /api/tokens/{id}` | Revoke a token |
| `tokens.get({ path })` | `GET /api/tokens/{id}` | Token details, masked |
| `tokens.list()` | `GET /api/tokens` | List tokens (masked) |

### Traces

| Method | Endpoint | Description |
|---|---|---|
| `traces.summary({ path })` | `GET /api/projects/{project_id}/traces/{trace_id}/summary` | Counts the errors, logs, spans and metrics a project stored for one trace. |

### Transactions

| Method | Endpoint | Description |
|---|---|---|
| `transactions.get({ path })` | `GET /api/projects/{project_id}/transactions/{transaction_id}` | Returns a single transaction with its full Sentry payload (spans, contexts, measurements, tags) for the performance detail view. |
| `transactions.getOverview({ path, query? })` | `GET /api/projects/{project_id}/transactions/overview` | Returns how the project is doing over a window: calls, failure rate, p50 and p95 against the window of the same length just before it, and the window's trend bucket by bucket. |
| `transactions.getPerformanceIssues({ path })` | `GET /api/projects/{project_id}/transactions/{transaction_id}/performance-issues` | Lists the N+1 queries of a transaction, with the spans they repeat and the performance issue each one is grouped in, when there is one. |
| `transactions.getQuery({ path, query? })` | `GET /api/projects/{project_id}/transactions/queries/{group}` | Returns one query shape over a window: how often it ran, its average and p95, its trend, the endpoints and jobs it runs in and its slowest calls. |
| `transactions.getSpans({ path })` | `GET /api/projects/{project_id}/transactions/{transaction_id}/spans` | Returns the indexed spans extracted from a transaction, ordered for the waterfall view (by start_timestamp ascending). |
| `transactions.getStatGroup({ path, query })` | `GET /api/projects/{project_id}/transactions/stats/group` | Returns the aggregate stats for a single transaction group — a direct lookup so the summary header works regardless of how many groups the project has. |
| `transactions.getStatGroupBreakdown({ path, query })` | `GET /api/projects/{project_id}/transactions/stats/group/breakdown` | Returns where one endpoint's time goes, averaged per call over its latest calls in the window: database, outgoing HTTP, cache, templates and the app's own code. |
| `transactions.getStatGroupTimeseries({ path, query })` | `GET /api/projects/{project_id}/transactions/stats/group/timeseries` | Returns one endpoint's trend over the window, every bucket present: how often it ran and failed, and its p50 and p95. |
| `transactions.getStats({ path, query? })` | `GET /api/projects/{project_id}/transactions/stats` | Returns paginated aggregate performance stats (count, time spent, p50/p95/p99 latency, failure rate) grouped by transaction name + op, the most time spent first unless `sort` asks otherwise. |
| `transactions.list({ path, query? })` | `GET /api/projects/{project_id}/transactions` | Lists transactions for a project with offset-based pagination (newest or slowest first), over a window of 90 days at most. |
| `transactions.listQueries({ path, query? })` | `GET /api/projects/{project_id}/transactions/queries` | Lists the database queries of a window grouped by their shape (values, comments and layout taken out), the most time spent in the database first, with how often each ran, its average, its slowest run and its share of that time. |

### Uptime

| Method | Endpoint | Description |
|---|---|---|
| `uptime.create({ path, body })` | `POST /api/projects/{project_id}/uptime` | Creates an uptime monitor in a project. |
| `uptime.delete({ path })` | `DELETE /api/projects/{project_id}/uptime/{monitor_id}` | Deletes an uptime monitor and its checks. |
| `uptime.get({ path })` | `GET /api/projects/{project_id}/uptime/{monitor_id}` | Gets one uptime monitor. |
| `uptime.list({ path })` | `GET /api/projects/{project_id}/uptime` | Lists a project's uptime monitors. |
| `uptime.listChecks({ path, query? })` | `GET /api/projects/{project_id}/uptime/{monitor_id}/checks` | Lists an uptime monitor's checks, newest first. |
| `uptime.update({ path, body })` | `PUT /api/projects/{project_id}/uptime/{monitor_id}` | Updates an uptime monitor. |

### Web Vitals

| Method | Endpoint | Description |
|---|---|---|
| `webVitals.getBreakdown({ path, query })` | `GET /api/projects/{project_id}/web-vitals/breakdown` | Returns one vital on each device or on each browser: where it is good and where it is not, the most measured first. |
| `webVitals.getSummary({ path, query? })` | `GET /api/projects/{project_id}/web-vitals` | Returns the project's performance score over the window, or one page's, with each vital's 75th percentile and the spread around it, average score and how many of its measurements rate good, needing improvement and poor. |
| `webVitals.getTimeseries({ path, query? })` | `GET /api/projects/{project_id}/web-vitals/timeseries` | Returns how the window's measurements rate bucket by bucket, every bucket present: how many were good, needed improvement and were poor. |
| `webVitals.listPages({ path, query? })` | `GET /api/projects/{project_id}/web-vitals/pages` | Returns the pages with web vitals in the window, the one whose improvement would raise the project's score the most first, or its score for one vital when `vital` names it. |
| `webVitals.listSamples({ path, query? })` | `GET /api/projects/{project_id}/web-vitals/samples` | Returns the window's worst measurements, ten at most, with where each happened: the page and its URL, the element, the browser, the device, the network and the page load's transaction. |
| `webVitals.listTargets({ path, query? })` | `GET /api/projects/{project_id}/web-vitals/targets` | Returns what the window's vitals were about: an LCP's element and the resource it loaded, a layout shift's element, an interaction's target. |

### plugins

| Method | Endpoint | Description |
|---|---|---|
| `plugins.configure({ path, body })` | `PUT /api/settings/plugins/{plugin}` | Chooses where an installed plugin runs. |
| `plugins.install({ query?, body })` | `POST /api/settings/plugins` | Installs a plugin package, or replaces the installed version of it. |
| `plugins.installFromRegistry({ path, query? })` | `POST /api/settings/plugins/registry/{plugin}` | Installs a published plugin, its newest version this Rustrak runs, verified against the signed index. |
| `plugins.list()` | `GET /api/plugins` | Lists the installed plugins and what each adds to the dashboard. |
| `plugins.projectSettings({ path })` | `GET /api/projects/{project_id}/plugin-settings/{plugin}` | Reads a plugin's settings in one project, without its secrets. |
| `plugins.registry()` | `GET /api/settings/plugins/registry` | Lists the plugins the signed registry publishes, with the version this Rustrak runs. |
| `plugins.registryReadme({ path })` | `GET /api/settings/plugins/registry/{plugin}/readme` | Reads a published plugin's README before it is installed, from the package the signed index lists. |
| `plugins.setProjectSettings({ path, body })` | `PUT /api/projects/{project_id}/plugin-settings/{plugin}` | Writes a plugin's settings in one project: only its project settings. |
| `plugins.setSettings({ path, body })` | `PUT /api/settings/plugins/{plugin}/settings` | Writes a plugin's settings for the whole instance, checked against its schema. |
| `plugins.settings({ path })` | `GET /api/settings/plugins/{plugin}/settings` | Reads a plugin's settings for the whole instance, without its secrets. |
| `plugins.shareIntegration({ path })` | `PUT /api/settings/plugins/{plugin}/integrations/{integration}` | Shares an integration with a plugin that sends directly: it may send through it wherever it says, never seeing its credentials. |
| `plugins.uninstall({ path, query? })` | `DELETE /api/settings/plugins/{plugin}` | Uninstalls a plugin, keeping its data unless `purge`. |
| `plugins.unshareIntegration({ path })` | `DELETE /api/settings/plugins/{plugin}/integrations/{integration}` | Stops sharing an integration with a plugin. |

<!-- api:end -->

## Related Packages

| Package | Description |
|---|---|
| [MCP server](https://rustrak.dev/sdks/mcp) | Built into the Rustrak server at `/mcp` — gives Claude, Cursor and other MCP clients direct access to your instance |

## What is Rustrak?

[Rustrak](https://rustrak.dev) is a self-hosted error tracking server written in Rust that accepts events from any Sentry SDK: point the SDK's DSN at it and nothing else changes. One container serves the API and the dashboard.

- [Getting Started](https://rustrak.dev/getting-started/overview)
- [Self-Hosting Guide](https://rustrak.dev/configuration/production)
- [API Reference](https://rustrak.dev/api-reference)
- [GitHub](https://github.com/rustrak/rustrak)

## License

[MIT](LICENSE)

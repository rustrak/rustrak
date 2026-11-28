---
"@rustrak/server": minor
---

Browser sign-in for the CLI: approve a code in the dashboard, get an API token.

On an instance with `OIDC_DISABLE_PASSWORD_LOGIN` the CLI could not sign in at
all — `POST /auth/login` answers 403, so the only way in was to create a token
by hand in the dashboard. This adds the handoff every other tool has: the CLI
opens the consent page, the user is already signed in (SSO included) and
approves, and the CLI receives an ordinary API token.

The flow is `GET`/`POST /api/cli/authorize` and `GET /api/cli/token`, with
PKCE S256 required even though the client is local — a loopback port is never a
secret — and the redirect limited to loopback addresses or an app scheme, so a
code can only be delivered to something on the machine that asked for it.

Deliberately not a second OAuth audience: the `/mcp` server binds its tokens to
`<PUBLIC_URL>/mcp` and issues `rto_` tokens that `/api` refuses by design.
Minting a real API token at the end keeps one credential type, and inherits
permission narrowing, project scoping, expiry and revocation from the token
system that already exists. The consent page offers read-only or full access and
an expiry, defaulting to read-only.

`/cli/authorize` is served from the dashboard and is not listed in the
dashboard's navigation: it is reached only from the CLI's browser handoff.

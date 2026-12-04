---
"@rustrak/server": minor
---

Two-factor sign-in with an authenticator app, asked on password, SSO and SSO linking, with recovery codes, admin reset, security emails and `OIDC_TRUST_PROVIDER_MFA` (@nasrulgunawan). Application metrics from Sentry `trace_metric` items, with metric pages, metric monitors, an API, MCP tools and a `metrics` permission. N+1 query detection that raises performance issues, tuned with `RUSTRAK_N_PLUS_ONE_*` variables (@Florian95). Uptime assertions on status code, headers and JSON body, in Sentry's format. Alert rules filter by issue type. Artifact bundles are assembled on disk one chunk at a time instead of in memory (@DanMeon).

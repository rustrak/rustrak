---
"@rustrak/server": minor
---

The MCP server and its OAuth sign-in follow `DASHBOARD_URL` when it is set, so a separate ingestion hostname only serves SDK traffic. The issuer, the consent page, the token endpoint and the resource tokens are bound to all move to the dashboard address, and a dashboard address alone is now enough for signing in. Assistants connected before keep working, since tokens bound to the `PUBLIC_URL` endpoint are still accepted. Point new connections at the endpoint the settings page shows, which also names both addresses when signing in is off.

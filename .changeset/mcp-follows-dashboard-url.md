---
"@rustrak/server": minor
---

The MCP server and its OAuth sign-in follow `DASHBOARD_URL` when it is set, so a separate ingestion hostname only serves SDK traffic. The issuer, the consent page and the token endpoint move to the dashboard address, new tokens are bound to its `/mcp` unless a client asks for the `PUBLIC_URL` one, and a dashboard address alone is now enough for signing in. Assistants connected before keep working while `PUBLIC_URL` still reaches `/mcp`, since tokens bound to that endpoint are still accepted. Point new connections at the endpoint the settings page shows, which also names both addresses when signing in is off.

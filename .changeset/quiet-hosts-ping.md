---
"@rustrak/server": minor
---

Uptime monitoring: Rustrak requests a URL on an interval, opens an issue after consecutive failures and resolves it on recovery, with dashboard pages, MCP tools and an `uptime` RBAC resource. Uptime checks and cron check-ins are their own storage kinds, and cron check-ins no longer have a fixed 90-day purge. Plugins gain scheduled tasks, background jobs and outbound HTTP to declared hosts. An API token can create narrower tokens, revoked with it. Unsupported permission pairs return a 400 naming the pair. Performance, queries and agent traces sort both ways (@Florian95). Streamed query spans keep their transaction, and an endpoint's totals sum every run (@simpros).

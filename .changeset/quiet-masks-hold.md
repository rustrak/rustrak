---
"@rustrak/server": patch
---

Alert channel secrets are never returned by the REST API or MCP and survive an update that leaves them out or sends the mask back. The performance page and Queries tab read their window from the index instead of every span, and the overview uses far less memory. MCP OAuth accepts CIMD clients such as ChatGPT that list `none` among their auth methods. Durations are written in the reader's language, and the performance overview, scope bar and DataTable columns lay out correctly (@Florian95).

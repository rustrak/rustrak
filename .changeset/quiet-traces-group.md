---
"@rustrak/server": minor
---

Exceptions are grouped by their stack trace, as Sentry does, and existing issues move to the new key with their next event. Plugins can read and act on issues and projects through `ctx.issues()`. A New event alert trigger, with alert cooldowns now counted per issue. `RUSTRAK_AUTH_TRUSTED_NETWORKS` signs requests from trusted networks in as the owner. Source maps and debug files are stored compressed with zstd and get their own retention. The User context shows custom fields, and nested event data renders as a tree.

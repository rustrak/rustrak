---
"@rustrak/server": patch
---

Forward a project's incoming events to a Sentry DSN, so Sentry keeps receiving them while you try Rustrak. Filter the projects list by platform and by recent activity. The Docker image now has a `HEALTHCHECK`, run by the new `rustrak healthcheck` subcommand. Built with Rust 1.100 and edition 2024.

---
"@rustrak/server": minor
---

Session Replay: receive, store and play browser and mobile replays from the Sentry SDKs, with a Replays page, a player, replays on issues and events, rage click and hydration error issues, and a Session replays permission (@ymajoros). Alert rules can have several triggers and fire when an issue is resolved, and an uptime monitor creates an alert for its outages in one click. Error timestamps are corrected for device clock drift and clamped when more than 60 seconds ahead, as Relay does (@WahidinAji). Cron check-ins lock only their own monitor on PostgreSQL, so one stalled monitor no longer times out the others (@ysemennikov).

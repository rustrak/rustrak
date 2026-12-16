---
"@rustrak/server": patch
---

On PostgreSQL, check-ins and cron sweeps now lock one monitor at a time. A slow write for one monitor no longer blocks check-ins for other existing monitors in the project.

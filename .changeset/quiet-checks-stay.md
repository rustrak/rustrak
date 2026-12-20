---
"@rustrak/server": patch
---

Security fix for uptime monitoring (GHSA-9447-8gg6-5rhc, reported by Qedix, @qedix): checks and alert deliveries never reach link-local or cloud metadata addresses, a check's reason no longer quotes the response, and a request the server makes for a user never gets the trust of `RUSTRAK_AUTH_TRUSTED_NETWORKS`. `RUSTRAK_UPTIME_ALLOW_PRIVATE_NETWORKS=off` closes private networks to checks. Plugins can offer permission-protected routes as MCP tools (@HassanHeydariNasab), and queries from v2 spans are read from `db.query.text` (@simpros).

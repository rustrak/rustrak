---
"@rustrak/server": patch
---

A plugin's public files are addressed on `PUBLIC_URL`. `publicUrl()` used the dashboard's origin, so with the dashboard on a host of its own the snippet a plugin such as Web Traffic shows pointed websites at an address they may not reach. The server now hands plugins its `PUBLIC_URL`, the address in every DSN.
